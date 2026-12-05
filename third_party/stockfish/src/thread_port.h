#ifndef LARPER_THREAD_PORT_H
#define LARPER_THREAD_PORT_H

#include <atomic>
#include <functional>
#include <memory>
#include <string>
#include <vector>

#include "memory.h"
#include "numa.h"
#include "search.h"

namespace Stockfish {

class Thread {
   public:
    Thread(Search::SharedState&,
           std::unique_ptr<Search::SearchManager>,
           usize,
           usize,
           usize,
           OptionalThreadToNumaNodeBinder);
    ~Thread() = default;

    void idle_loop() {}
    void start_searching();
    void clear_worker();
    void run_custom_job(std::function<void()> f) {
        if (f)
            f();
    }
    void ensure_network_replicated() {}
    void wait_for_search_finished() {}
    usize id() const { return idx; }

    LargePagePtr<Search::Worker> worker;
    std::function<void()>        jobFunc;

   private:
    usize idx;
};

class ThreadPool {
   public:
    ThreadPool() = default;

    ~ThreadPool() { threads.clear(); }

    ThreadPool(const ThreadPool&)            = delete;
    ThreadPool(ThreadPool&&)                 = delete;
    ThreadPool& operator=(const ThreadPool&) = delete;
    ThreadPool& operator=(ThreadPool&&)      = delete;

    void  start_thinking(const OptionsMap&, Position&, Search::LimitsType);
    void  run_on_thread(usize, std::function<void()> f) {
        if (f)
            f();
    }
    void  wait_on_thread(usize) {}
    usize num_threads() const { return 1; }
    void  clear();
    void  set(const NumaConfig&,
              Search::SharedState,
              const Search::SearchManager::UpdateContext&);

    Search::SearchManager* main_manager();
    Thread*                main_thread() const { return threads.front().get(); }
    u64                    nodes_searched() const;
    u64                    tb_hits() const;
    Thread*                get_best_thread() const { return main_thread(); }
    void                   start_searching() {}
    void                   wait_for_search_finished() const {}

    usize numa_nodes() const { return 1; }
    std::vector<usize> get_bound_thread_to_numa_node() const { return {}; }
    std::vector<usize> get_bound_thread_count_by_numa_node() const { return {}; }

    auto begin() { return threads.begin(); }
    auto end() { return threads.end(); }
    auto begin() const { return threads.begin(); }
    auto end() const { return threads.end(); }
    usize size() const { return threads.size(); }

    std::atomic_bool stop{false};
    std::atomic_bool ponder{false};
    bool             increaseDepth = true;

   private:
    std::vector<std::unique_ptr<Thread>> threads;
};

}  // namespace Stockfish

#endif
