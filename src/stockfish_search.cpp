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
#include "nnue/network.h"
#include "position.h"
#include "search.h"
#include "thread.h"
#include "tt.h"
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
    printf("stockfish 17 search core\n");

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
        printf("nnue load failed (%d MiB)\n", (int) (nnueSize >> 20));
        return 1;
    }
    printf("nnue loaded: %d MiB\n", (int) (nnueSize >> 20));

    Search::SharedState shared(options, threads, tt, histories, network);

    Search::SearchManager::UpdateContext updates;
    updates.onUpdateNoMoves = [](const Search::InfoShort&) {};
    updates.onUpdateFull = [](const Search::InfoFull& info) {
        printf("info depth %d score %d nodes %d\n", info.depth, info.score,
               (int) info.nodes);
    };
    updates.onIter = [](const Search::InfoIteration&) {};
    updates.onBestmove = [](std::string_view bestmove, std::string_view) {
        std::string move(bestmove);
        printf("bestmove %s\n", move.c_str());
    };
    updates.onStart = []() {};

    threads.set(NumaConfig{}, shared, updates);
    tt.resize(16, threads);

    Position position;
    position.set_start();

    Search::LimitsType limits;
    limits.depth = 6;
    limits.startTime = now();

    threads.start_thinking(options, position, limits);
    threads.wait_for_search_finished();
    printf("search done\n");
    return 0;
}
