// Single-thread support layer for the Stockfish 17 search port.
// This file is compiled only with -DLARPER_SF_PORT.

#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <map>
#include <memory>
#include <new>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

#include "evaluate.h"
#include "movegen.h"
#include "position.h"
#include "search.h"
#include "thread.h"
#include "ucioption.h"

extern "C" void* malloc(size_t);
extern "C" void  free(void*);
extern "C" void  abort(void);
extern "C" int   printf(const char*, ...);
extern "C" void* memcpy(void*, const void*, size_t);
extern "C" void* memset(void*, int, size_t);
extern "C" void* memmove(void*, const void*, size_t);
extern "C" int   memcmp(const void*, const void*, size_t);
extern "C" long  thread_create(void (*)(void*), void*);
extern "C" long  thread_park(void);
extern "C" long  thread_unpark(long);
extern "C" void  task_yield(void);

static void* aligned_alloc_port(size_t, size_t);
static void  aligned_free_port(void*);

extern "C" int abs(int value) { return value < 0 ? -value : value; }
extern "C" double log10(double value) { return __builtin_log10(value); }
extern "C" double pow(double base, double exponent) { return __builtin_pow(base, exponent); }

void* operator new(size_t size, const std::nothrow_t&) noexcept { return malloc(size ? size : 1); }
void  operator delete(void* pointer, const std::nothrow_t&) noexcept { free(pointer); }
void* operator new(size_t size, std::align_val_t alignment) {
    void* pointer = aligned_alloc_port(size_t(alignment), size ? size : 1);
    if (!pointer)
        abort();
    return pointer;
}
void operator delete(void* pointer, std::align_val_t) noexcept { aligned_free_port(pointer); }
void operator delete(void* pointer, size_t, std::align_val_t) noexcept { aligned_free_port(pointer); }

extern "C" int __popcountdi2(unsigned long long value) {
    int count = 0;
    while (value) {
        value &= value - 1;
        ++count;
    }
    return count;
}

extern "C" long larper_now_ms() {
    long ticks;
    __asm__ volatile("movq $3, %%rax; xorq %%rdi, %%rdi; xorq %%rsi, %%rsi; xorq %%rdx, %%rdx; int $0x80"
                     : "=a"(ticks)
                     :
                     : "rcx", "r11", "memory");
    return ticks * 10;
}

static void* aligned_alloc_port(size_t alignment, size_t size) {
    if (alignment < sizeof(void*))
        alignment = sizeof(void*);
    void* raw = malloc(size + alignment + sizeof(void*));
    if (!raw)
        return nullptr;
    uintptr_t base = reinterpret_cast<uintptr_t>(raw) + sizeof(void*);
    uintptr_t aligned = (base + alignment - 1) & ~(uintptr_t(alignment) - 1);
    reinterpret_cast<void**>(aligned)[-1] = raw;
    return reinterpret_cast<void*>(aligned);
}

static void aligned_free_port(void* pointer) {
    if (pointer)
        free(reinterpret_cast<void**>(pointer)[-1]);
}

namespace Stockfish {

void* std_aligned_alloc(usize alignment, usize size) { return aligned_alloc_port(alignment, size); }
void  std_aligned_free(void* pointer) { aligned_free_port(pointer); }

void* aligned_large_pages_alloc_with_hint(usize size, bool) {
    return aligned_alloc_port(4096, size);
}
void* aligned_large_pages_alloc(usize size) { return aligned_alloc_port(4096, size); }
void  aligned_large_pages_free(void* pointer) { aligned_free_port(pointer); }
bool  has_large_pages() { return false; }

Thread::Thread(Search::SharedState&                   sharedState,
               std::unique_ptr<Search::SearchManager> sm,
               usize                                  idx,
               usize                                  numaThreadId,
               usize                                  numaTotalThreads,
               OptionalThreadToNumaNodeBinder         binder) :
    idx(idx),
    thread_id(-1) {
    worker = make_unique_large_page<Search::Worker>(
      sharedState, std::move(sm), idx, numaThreadId, numaTotalThreads, binder());

    if (idx > 0)
        thread_id = thread_create(&Thread::thread_entry, this);
}

Thread::~Thread() = default;

void Thread::thread_entry(void* argument) {
    static_cast<Thread*>(argument)->idle_loop();
    for (;;)
        task_yield();
}

void Thread::idle_loop() {
    for (;;) {
        while (!job.load(std::memory_order_acquire))
            thread_park();

        job.store(false, std::memory_order_release);
        finished.store(false, std::memory_order_release);
        if (worker)
            worker->start_searching();
        finished.store(true, std::memory_order_release);
    }
}

void Thread::start_searching() {
    if (idx == 0 || thread_id < 0)
        return;
    job.store(true, std::memory_order_release);
    thread_unpark(thread_id);
}

void Thread::clear_worker() {
    if (worker)
        worker->clear();
}

void Thread::run_custom_job(std::function<void()> f) {
    if (f)
        f();
}

void Thread::ensure_network_replicated() {
    if (worker)
        worker->ensure_network_replicated();
}

void Thread::wait_for_search_finished() {
    if (idx == 0)
        return;
    while (!finished.load(std::memory_order_acquire))
        task_yield();
}

void ThreadPool::set(const NumaConfig&,
                     Search::SharedState                         sharedState,
                     const Search::SearchManager::UpdateContext& updateContext,
                     usize                                       threadCount) {
    threads.clear();

    auto manager = std::make_unique<Search::SearchManager>(updateContext);
    threads.emplace_back(std::make_unique<Thread>(
      sharedState, std::move(manager), 0, 0, threadCount, OptionalThreadToNumaNodeBinder()));

    if (threadCount <= 1)
        return;

    for (usize index = 1; index < threadCount; ++index) {
        auto helperManager = std::make_unique<Search::SearchManager>(updateContext);
        auto thread        = std::make_unique<Thread>(sharedState, std::move(helperManager), index,
                                                      index, threadCount,
                                                      OptionalThreadToNumaNodeBinder());
        if (!thread->has_native_thread())
            break;
        threads.emplace_back(std::move(thread));
    }
}

void ThreadPool::clear() {
    for (auto&& thread : threads)
        thread->clear_worker();

    if (!threads.empty())
        main_manager()->tm.clear();
}

void ThreadPool::start_thinking(const OptionsMap& options,
                                Position&         pos,
                                Search::LimitsType limits) {
    main_thread()->wait_for_search_finished();

    stop           = false;
    ponder         = limits.ponderMode;
    increaseDepth  = true;

    Search::RootMoves rootMoves;
    for (Move move : MoveList<ALL>(pos))
        rootMoves.emplace_back(move);

    auto tbConfig = Tablebases::rank_root_moves(options, pos, rootMoves);

    for (auto&& thread : threads) {
        thread->wait_for_search_finished();

        auto& worker = *thread->worker;
        worker.limits          = limits;
        worker.nodes           = 0;
        worker.tbHits          = 0;
        worker.bestMoveChanges = 0;
        worker.nmpMinPly       = 0;
        worker.rootDepth       = 0;
        worker.rootMoves       = rootMoves;
        worker.rootPos.copy_from(pos);
        worker.tbConfig = tbConfig;
    }

    main_thread()->worker->start_searching();
}

void ThreadPool::start_searching() {
    for (usize index = 1; index < threads.size(); ++index)
        threads[index]->start_searching();
}

void ThreadPool::wait_for_search_finished() const {
    for (usize index = 1; index < threads.size(); ++index)
        threads[index]->wait_for_search_finished();
}

void ThreadPool::run_on_thread(usize threadId, std::function<void()> f) {
    if (threadId < threads.size())
        threads[threadId]->run_custom_job(std::move(f));
}

void ThreadPool::wait_on_thread(usize threadId) {
    if (threadId < threads.size())
        threads[threadId]->wait_for_search_finished();
}

Thread* ThreadPool::get_best_thread() const {
    Thread* bestThread = threads.front().get();
    Value   minScore   = VALUE_INFINITE;

    std::vector<std::pair<Move, i64>> votes;
    auto vote = [&](Move move, i64 weight) {
        for (auto& entry : votes) {
            if (entry.first == move) {
                entry.second += weight;
                return;
            }
        }
        votes.emplace_back(move, weight);
    };
    auto vote_count = [&](Move move) {
        for (auto&& entry : votes)
            if (entry.first == move)
                return entry.second;
        return i64(0);
    };

    for (auto&& th : threads) {
        if (!th->worker || th->worker->rootMoves.empty())
            continue;
        minScore = std::min(minScore, th->worker->rootMoves[0].score);
    }

    for (auto&& th : threads) {
        if (!th->worker || th->worker->rootMoves.empty()
            || th->worker->rootMoves[0].pv.empty())
            continue;
        vote(th->worker->rootMoves[0].pv[0],
             th->worker->rootMoves[0].score - minScore + 14);
    }

    for (auto&& th : threads) {
        if (!th->worker || th->worker->rootMoves.empty()
            || th->worker->rootMoves[0].pv.empty())
            continue;
        const auto& bestThreadMove = bestThread->worker->rootMoves[0];
        const auto& newThreadMove  = th->worker->rootMoves[0];
        if (bestThreadMove.pv.empty())
            continue;

        const auto bestThreadMoveVote = vote_count(bestThreadMove.pv[0]);
        const auto newThreadMoveVote  = vote_count(newThreadMove.pv[0]);

        const bool bestThreadDecisive = bestThreadMove.score != -VALUE_INFINITE
                                     && is_decisive(bestThreadMove.score)
                                     && !bestThreadMove.is_inexact();
        const bool newThreadDecisive = newThreadMove.score != -VALUE_INFINITE
                                    && is_decisive(newThreadMove.score)
                                    && !newThreadMove.is_inexact();

        if (bestThreadDecisive) {
            if (newThreadDecisive && std::abs(newThreadMove.score) > std::abs(bestThreadMove.score))
                bestThread = th.get();
        } else if (newThreadDecisive
                   || (!is_loss(newThreadMove.score)
                       && (newThreadMoveVote > bestThreadMoveVote
                           || (newThreadMoveVote == bestThreadMoveVote
                               && newThreadMove.pv.size() > bestThreadMove.pv.size())))) {
            bestThread = th.get();
        }
    }

    return bestThread;
}

Search::SearchManager* ThreadPool::main_manager() { return main_thread()->worker->main_manager(); }

u64 ThreadPool::nodes_searched() const {
    u64 total = 0;
    for (auto&& thread : threads) {
        if (thread->worker)
            total += u64(thread->worker->nodes);
    }
    return total;
}

u64 ThreadPool::tb_hits() const {
    u64 total = 0;
    for (auto&& thread : threads) {
        if (thread->worker)
            total += u64(thread->worker->tbHits);
    }
    return total;
}

#if !defined(LARPER_SF_NNUE)
Value Eval::evaluate(const Eval::NNUE::Network&,
                     const Position&                pos,
                     Eval::NNUE::AccumulatorStack&,
                     Eval::NNUE::AccumulatorCaches&) {
    const int white = 100 * int(pos.count<PAWN>(WHITE)) + pos.non_pawn_material(WHITE);
    const int black = 100 * int(pos.count<PAWN>(BLACK)) + pos.non_pawn_material(BLACK);
    const int score = white - black;
    return pos.side_to_move() == WHITE ? score : -score;
}
#endif

std::string port_move(Move m) {
    if (m == Move::none())
        return "(none)";
    std::string out;
    const int from = int(m.from_sq());
    const int to   = int(m.to_sq());
    out += char('a' + from % 8);
    out += char('1' + from / 8);
    out += char('a' + to % 8);
    out += char('1' + to / 8);
    if (m.type_of() == PROMOTION)
        out += "nbrq"[int(m.promotion_type()) - int(KNIGHT)];
    return out;
}

void dbg_print() {}
bool dbg_hit_on(bool, int) { return false; }
i64  dbg_mean_of(i64) { return 0; }
i64  dbg_stdev_of(i64) { return 0; }
i64  dbg_extremes_of(i64) { return 0; }
void dbg_correl_of(i64, i64) {}
void dbg_clear() {}

class UCIEngine {
   public:
    static int to_cp(Value, const Position&);
};

int UCIEngine::to_cp(Value value, const Position&) { return int(value); }

namespace Tablebases {
int MaxCardinality = 0;

WDLScore probe_wdl(Position&, ProbeState* state) {
    if (state)
        *state = FAIL;
    return WDLDraw;
}

bool root_probe(Position&, Search::RootMoves&, bool, bool, const std::function<bool()>&) {
    return false;
}

bool root_probe_wdl(Position&, Search::RootMoves&, bool) { return false; }

Config rank_root_moves(const OptionsMap&, Position&, Search::RootMoves&, bool, const std::function<bool()>&) {
    return Config{};
}
}  // namespace Tablebases

}  // namespace Stockfish

