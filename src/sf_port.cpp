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

Thread::Thread(Search::SharedState&            sharedState,
               std::unique_ptr<Search::SearchManager> sm,
               usize                          idx,
               usize                          numaThreadId,
               usize                          numaTotalThreads,
               OptionalThreadToNumaNodeBinder binder) :
    idx(idx) {
    worker = make_unique_large_page<Search::Worker>(
      sharedState, std::move(sm), idx, numaThreadId, numaTotalThreads, binder());
}

void Thread::start_searching() {
    if (worker)
        worker->start_searching();
}

void Thread::clear_worker() {
    if (worker)
        worker->clear();
}

void ThreadPool::set(const NumaConfig&,
                     Search::SharedState                         sharedState,
                     const Search::SearchManager::UpdateContext& updateContext) {
    threads.clear();
    auto manager = std::make_unique<Search::SearchManager>(updateContext);
    threads.emplace_back(std::make_unique<Thread>(
      sharedState, std::move(manager), 0, 0, 1, OptionalThreadToNumaNodeBinder()));
}

void ThreadPool::clear() {
    if (!threads.empty() && main_thread()->worker)
        main_thread()->worker->clear();
}

void ThreadPool::start_thinking(const OptionsMap& options,
                                Position&         pos,
                                Search::LimitsType limits) {
    stop = false;
    ponder = limits.ponderMode;
    increaseDepth = true;

    Search::RootMoves rootMoves;
    for (Move move : MoveList<ALL>(pos))
        rootMoves.emplace_back(move);

    auto tbConfig = Tablebases::rank_root_moves(options, pos, rootMoves);

    auto* main = main_thread();
    auto& worker = *main->worker;
    worker.limits = limits;
    worker.nodes = 0;
    worker.tbHits = 0;
    worker.bestMoveChanges = 0;
    worker.nmpMinPly = 0;
    worker.rootDepth = 0;
    worker.rootMoves = rootMoves;
    worker.rootPos.set_start();
    worker.rootPos.copy_state_infos(pos);
    worker.tbConfig = tbConfig;
    main->start_searching();
}

Search::SearchManager* ThreadPool::main_manager() { return main_thread()->worker->main_manager(); }

u64 ThreadPool::nodes_searched() const {
    return threads.empty() ? 0 : u64(main_thread()->worker->nodes);
}

u64 ThreadPool::tb_hits() const {
    return threads.empty() ? 0 : u64(main_thread()->worker->tbHits);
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

std::string Stockfish::Position::fen() const {
    return "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
}

std::optional<Stockfish::PositionSetError> Stockfish::Position::set(const std::string&, bool) {
    set_start();
    return std::nullopt;
}

std::optional<Stockfish::PositionSetError> Stockfish::Position::set(const std::string&, Color) {
    set_start();
    return std::nullopt;
}
