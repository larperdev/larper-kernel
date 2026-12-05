// Single-thread Stockfish 17 search harness for larper.
// Built only with -DLARPER_SF_PORT.

#include <cstdint>
#include <map>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "history.h"
#include "misc.h"
#include "movegen.h"
#include "nnue/network.h"
#include "position.h"
#include "search.h"
#include "thread.h"
#include "tt.h"
#include "sf_bench.h"
#include "ucioption.h"

using namespace Stockfish;

extern "C" int printf(const char*, ...);

static inline long syscall1(long number, long argument) {
    long result;
    __asm__ volatile("int $0x80"
                     : "=a"(result)
                     : "a"(number), "D"(argument)
                     : "rcx", "r11", "memory");
    return result;
}

static constexpr unsigned long NNUE_MODULE_BASE = 0xFFFFD00000000000UL;

static char bench_bestmove[8];
static int  bench_bestmove_len;

static Move parse_move(Position& position, const std::string& text) {
    if (text.size() < 4 || text[0] < 'a' || text[0] > 'h' || text[1] < '1' || text[1] > '8'
        || text[2] < 'a' || text[2] > 'h' || text[3] < '1' || text[3] > '8')
        return Move::none();
    const Square from = make_square(File(text[0] - 'a'), Rank(text[1] - '1'));
    const Square to   = make_square(File(text[2] - 'a'), Rank(text[3] - '1'));
    const PieceType promotion =
      text.size() > 4 ? (text[4] == 'n' ? KNIGHT
                        : text[4] == 'b' ? BISHOP
                        : text[4] == 'r' ? ROOK
                        : text[4] == 'q' ? QUEEN
                                         : KNIGHT)
                      : KNIGHT;
    for (Move move : MoveList<ALL>(position)) {
        if (move.from_sq() != from || move.to_sq() != to)
            continue;
        if (move.type_of() == PROMOTION && move.promotion_type() != promotion)
            continue;
        return move;
    }
    return Move::none();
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

int main() {
    printf("stockfish bench core\n");

    OptionsMap options;
    add_options(options);

    ThreadPool threads;
    TranspositionTable tt;

    SharedHistories histories(1);
    auto networkOwner = std::make_unique<Eval::NNUE::Network>();
    auto* networkPtr   = networkOwner.get();
    LazyNumaReplicatedSystemWide<Eval::NNUE::Network> network(std::move(networkOwner));

    const long nnueSize = syscall1(23, (long) NNUE_MODULE_BASE);
    if (nnueSize <= 0) {
        printf("nnue module unavailable\n");
        return 1;
    }
    if (!networkPtr->load_memory(reinterpret_cast<const u8*>(NNUE_MODULE_BASE),
                                 static_cast<usize>(nnueSize))) {
        printf("nnue load failed\n");
        return 1;
    }
    printf("nnue loaded: %d MiB\n", (int) (nnueSize >> 20));

    Search::SharedState shared(options, threads, tt, histories, network);

    Search::SearchManager::UpdateContext updates;
    updates.onUpdateNoMoves = [](const Search::InfoShort&) {};
    updates.onUpdateFull = [](const Search::InfoFull&) {};
    updates.onIter = [](const Search::InfoIteration&) {};
    updates.onBestmove = [](std::string_view bestmove, std::string_view) {
        bench_bestmove_len = int(bestmove.size() > 7 ? 7 : bestmove.size());
        for (int i = 0; i < bench_bestmove_len; ++i)
            bench_bestmove[i] = bestmove[i];
        bench_bestmove[bench_bestmove_len] = 0;
    };
    updates.onStart = []() {};

    threads.set(NumaConfig{}, shared, updates, 1);
    tt.resize(16, threads);

    bool      chess960 = false;
    int       positionCount = 0;
    long long totalNodes    = 0;

    for (const char* line : BENCH_LINES) {
        const std::string command(line);
        if (command.rfind("setoption name UCI_Chess960 value ", 0) == 0) {
            chess960 = command.find("true") != std::string::npos;
            continue;
        }

        std::string fen   = command;
        std::string moves;
        const auto  split = command.find(" moves ");
        if (split != std::string::npos) {
            fen   = command.substr(0, split);
            moves = command.substr(split + 7);
        }

        Position position;
        if (position.set(fen, chess960).has_value()) {
            printf("invalid fen: %s\n", fen.c_str());
            return 2;
        }

        std::size_t offset = 0;
        while (offset < moves.size()) {
            while (offset < moves.size() && moves[offset] == ' ')
                ++offset;
            const std::size_t end = moves.find(' ', offset);
            const std::string token = moves.substr(offset, end - offset);
            if (token.empty())
                break;
            const Move move = parse_move(position, token);
            if (move == Move::none()) {
                printf("invalid move: %s\n", token.c_str());
                return 3;
            }
            position.do_move(move);
            offset = end == std::string::npos ? moves.size() : end + 1;
        }

        Search::LimitsType limits;
        limits.depth     = 6;
        limits.startTime = now();
        bench_bestmove_len = 0;
        threads.start_thinking(options, position, limits);
        threads.wait_for_search_finished();

        const unsigned nodes = unsigned(threads.nodes_searched());
        totalNodes += nodes;
        ++positionCount;
        printf("position %d nodes %u bestmove %s\n", positionCount, nodes, bench_bestmove);
    }

    printf("bench total nodes %d in %d positions\n", (int) totalNodes, positionCount);
    return 0;
}
