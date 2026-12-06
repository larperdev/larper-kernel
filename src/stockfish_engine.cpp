// Persistent Stockfish search service for larper.
//
// The engine runs in its own ring-3 process (keeping GPLv3 code out of the
// kernel) and exposes a small text protocol over a kernel IPC channel named
// "engine".  Requests are newline-free ASCII messages:
//
//   ping <reply> <id>                       -> pong <id>
//   info <reply> <id>                       -> info <id> threads ... hash ...
//   newgame                                  -> clears histories and the TT
//   search <reply> <id> <depth> <movetime_ms> <fen>
//                                           -> bestmove <id> <move> nodes <count>
//   quit                                    -> exits
//
// The service channel carries requests only.  Replies go to the client's own
// reply channel so a polling client can never consume its own request.
//
// Depth is clamped to 0..24, movetime to 0..600000 ms; at least one limit must
// be nonzero.  A single search runs at a time.

#include <cstdint>
#include <memory>
#include <string>
#include <string_view>

#include "misc.h"
#include "nnue/network.h"
#include "position.h"
#include "search.h"
#include "thread.h"
#include "tt.h"
#include "ucioption.h"

using namespace Stockfish;

extern "C" long debug_write(const char* buffer, unsigned long length);
extern "C" long cpu_count(void);
extern "C" long channel_create(void);
extern "C" long channel_send(long channel, const void* buffer, unsigned long length);
extern "C" long channel_recv(long channel, void* buffer, unsigned long capacity);
extern "C" long channel_close(long channel);
extern "C" long service_register(const char* name, long channel);
extern "C" void sleep_ticks(long ticks);

static inline long syscall1(long number, long argument) {
    long result;
    __asm__ volatile("int $0x80"
                     : "=a"(result)
                     : "a"(number), "D"(argument)
                     : "rcx", "r11", "memory");
    return result;
}

static constexpr unsigned long NNUE_MODULE_BASE = 0xFFFFD00000000000UL;
static constexpr int           MAX_DEPTH        = 24;

static char     reply_bestmove[8];
static int      reply_bestmove_len;
static unsigned reply_nodes;

static void log_line(const char* text) {
    unsigned long length = 0;
    while (text[length])
        ++length;
    debug_write(text, length);
}

// Size the transposition table from the frames the kernel reports free after
// the worker pool and its stacks have been allocated.  Leave 384 MiB for the
// kernel, desktop, and search headroom; cap at 512 MiB so the 2 GiB user heap
// window still covers 64 workers plus the table.
static int choose_hash_mb() {
    unsigned long info[19] = {};
    if (syscall1(21, (long) info) != 0)
        return 64;

    const unsigned long freeMb    = info[3] * 4096UL / (1024UL * 1024UL);
    const unsigned long reserveMb = 384;
    if (freeMb <= reserveMb + 64)
        return 64;

    unsigned long candidate = freeMb - reserveMb;
    if (candidate > 512)
        candidate = 512;
    return int(candidate);
}

static void add_options(OptionsMap& options) {
    options.add("Threads", Option(1, 1, 64));
    options.add("Hash", Option(16, 1, 1024));
    options.add("MultiPV", Option(1, 1, 500));
    options.add("Skill Level", Option(20, 0, 20));
    options.add("UCI_LimitStrength", Option(false));
    options.add("UCI_Elo", Option(1350, 1320, 3190));
    options.add("Move Overhead", Option(10, 0, 5000));
    options.add("Ponder", Option(false));
    options.add("Syzygy50MoveRule", Option(true));
    options.add("UCI_ShowWDL", Option(false));
    options.add("nodestime", Option(0, 0, 10000));
    options.add("NumaPolicy", Option("none"));
}

static int parse_uint(const std::string& text, int fallback) {
    int  value  = 0;
    bool digits = false;
    for (char c : text) {
        if (c < '0' || c > '9')
            return fallback;
        if (value > 1000000)
            return fallback;
        value  = value * 10 + (c - '0');
        digits = true;
    }
    return digits ? value : fallback;
}

static bool send_reply(long channel, const std::string& reply) {
    return channel_send(channel, reply.data(), reply.size()) == 0;
}

static void run_search(long               reply_channel,
                       const std::string& id,
                       int                depth,
                       long               movetime,
                       const std::string& fen,
                       OptionsMap&        options,
                       ThreadPool&        threads) {
    Position position;
    if (position.set(fen, false).has_value()) {
        send_reply(reply_channel, "error " + id + " invalid fen");
        return;
    }

    depth    = depth < 0 ? 0 : (depth > MAX_DEPTH ? MAX_DEPTH : depth);
    movetime = movetime < 0 ? 0 : (movetime > 600000 ? 600000 : movetime);

    Search::LimitsType limits;
    limits.depth     = depth;
    limits.movetime  = TimePoint(movetime);
    limits.startTime = now();

    reply_bestmove_len = 0;
    reply_bestmove[0]  = 0;
    reply_nodes        = 0;

    threads.start_thinking(options, position, limits);
    threads.wait_for_search_finished();

    reply_nodes = unsigned(threads.nodes_searched());

    std::string reply = "bestmove " + id + " ";
    if (reply_bestmove_len > 0)
        reply.append(reply_bestmove, std::size_t(reply_bestmove_len));
    else
        reply += "(none)";
    reply += " nodes ";
    reply += std::to_string(reply_nodes);

    send_reply(reply_channel, reply);
}

int main() {
    OptionsMap        options;
    ThreadPool        threads;
    TranspositionTable tt;

    add_options(options);

    SharedHistories histories(1);
    auto networkOwner = std::make_unique<Eval::NNUE::Network>();
    auto* networkPtr  = networkOwner.get();
    LazyNumaReplicatedSystemWide<Eval::NNUE::Network> network(std::move(networkOwner));

    const long nnueSize = syscall1(23, (long) NNUE_MODULE_BASE);
    if (nnueSize <= 0) {
        log_line("engine: nnue module unavailable\n");
        return 1;
    }
    if (!networkPtr->load_memory(reinterpret_cast<const u8*>(NNUE_MODULE_BASE),
                                 static_cast<usize>(nnueSize))) {
        log_line("engine: nnue load failed\n");
        return 1;
    }

    Search::SharedState shared(options, threads, tt, histories, network);

    Search::SearchManager::UpdateContext updates;
    updates.onUpdateNoMoves = [](const Search::InfoShort&) {};
    updates.onUpdateFull    = [](const Search::InfoFull&) {};
    updates.onIter          = [](const Search::InfoIteration&) {};
    updates.onBestmove      = [](std::string_view bestmove, std::string_view) {
        reply_bestmove_len = int(bestmove.size() > 7 ? 7 : bestmove.size());
        for (int i = 0; i < reply_bestmove_len; ++i)
            reply_bestmove[i] = bestmove[i];
        reply_bestmove[reply_bestmove_len] = 0;
    };
    updates.onStart = []() {};

    const long detectedCpus = cpu_count();
    long       threadCount  = detectedCpus;
    if (threadCount < 1)
        threadCount = 1;
    if (threadCount > 64)
        threadCount = 64;
    threads.set(NumaConfig{}, shared, updates, usize(threadCount));
    log_line(("engine: pool " + std::to_string(threads.size()) + " workers\n").c_str());
    const int hashMb = choose_hash_mb();
    tt.resize(hashMb, threads);

    const long channel = channel_create();
    if (channel < 0) {
        log_line("engine: channel create failed\n");
        return 1;
    }
    if (service_register("engine", channel) != 0) {
        log_line("engine: service register failed\n");
        channel_close(channel);
        return 1;
    }

    log_line("engine: ready\n");

    char buffer[256];
    for (;;) {
        long length;
        do {
            length = channel_recv(channel, buffer, sizeof(buffer));
            if (length < 0)
                sleep_ticks(1);
        } while (length < 0);

        const std::string request(buffer, std::size_t(length));
        if (request == "quit") {
            break;
        } else if (request.rfind("info ", 0) == 0) {
            std::string       rest = request.substr(5);
            const std::size_t split = rest.find(' ');
            const long        reply_channel = parse_uint(rest.substr(0, split), 0);
            const std::string id = split == std::string::npos ? "0" : rest.substr(split + 1);
            if (reply_channel > 0)
                send_reply(reply_channel,
                           "info " + id + " threads " + std::to_string(threadCount) + " hash "
                             + std::to_string(hashMb) + " cpus " + std::to_string(detectedCpus)
                             + " nnue 1");
        } else if (request == "newgame") {
            threads.clear();
            tt.clear(threads);
        } else if (request.rfind("ping ", 0) == 0) {
            std::string       rest = request.substr(5);
            const std::size_t split = rest.find(' ');
            const std::string reply_channel = rest.substr(0, split);
            const std::string id = split == std::string::npos ? "0" : rest.substr(split + 1);
            if (parse_uint(reply_channel, 0) > 0)
                send_reply(parse_uint(reply_channel, 0), "pong " + id);
        } else if (request.rfind("search ", 0) == 0) {
            std::string       rest = request.substr(7);
            const std::size_t reply_end = rest.find(' ');
            if (reply_end == std::string::npos) {
                log_line("engine: malformed search\n");
                continue;
            }
            const long        reply_channel = parse_uint(rest.substr(0, reply_end), 0);
            rest.erase(0, reply_end + 1);

            const std::size_t id_end = rest.find(' ');
            if (id_end == std::string::npos) {
                log_line("engine: malformed search\n");
                continue;
            }
            const std::string id = rest.substr(0, id_end);
            rest.erase(0, id_end + 1);

            const std::size_t depth_end = rest.find(' ');
            if (depth_end == std::string::npos) {
                if (reply_channel > 0)
                    send_reply(reply_channel, "error " + id + " malformed search");
                continue;
            }
            const int depth = parse_uint(rest.substr(0, depth_end), -1);
            rest.erase(0, depth_end + 1);

            const std::size_t time_end = rest.find(' ');
            if (time_end == std::string::npos) {
                log_line("engine: malformed search\n");
                if (reply_channel > 0)
                    send_reply(reply_channel, "error " + id + " malformed search");
                continue;
            }
            const long        movetime = parse_uint(rest.substr(0, time_end), -1);
            const std::string fen      = rest.substr(time_end + 1);
            if (reply_channel <= 0 || depth < 0 || movetime < 0 || (depth == 0 && movetime == 0)
                || fen.empty()) {
                log_line("engine: malformed search\n");
                if (reply_channel > 0)
                    send_reply(reply_channel, "error " + id + " malformed search");
                continue;
            }

            run_search(reply_channel, id, depth, movetime, fen, options, threads);
        } else {
            log_line("engine: unknown command\n");
        }
    }

    channel_close(channel);
    return 0;
}
