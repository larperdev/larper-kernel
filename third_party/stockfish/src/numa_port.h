#ifndef LARPER_NUMA_PORT_H
#define LARPER_NUMA_PORT_H

#include <cstddef>
#include <functional>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

namespace Stockfish {

using CpuIndex  = std::size_t;
using NumaIndex = std::size_t;

struct NumaReplicatedAccessToken {
    NumaIndex index = 0;
    NumaIndex get_numa_index() const { return index; }
};

struct NumaConfig {};

struct NumaReplicationContext {};

template<typename T>
class LazyNumaReplicatedSystemWide {
   public:
    LazyNumaReplicatedSystemWide() :
        instance(std::make_unique<T>()) {}
    explicit LazyNumaReplicatedSystemWide(NumaReplicationContext&) :
        instance(std::make_unique<T>()) {}
    explicit LazyNumaReplicatedSystemWide(std::unique_ptr<T>&& source) :
        instance(std::move(source)) {}

    LazyNumaReplicatedSystemWide(const LazyNumaReplicatedSystemWide&)            = delete;
    LazyNumaReplicatedSystemWide(LazyNumaReplicatedSystemWide&&) noexcept        = default;
    LazyNumaReplicatedSystemWide& operator=(const LazyNumaReplicatedSystemWide&) = delete;
    LazyNumaReplicatedSystemWide& operator=(LazyNumaReplicatedSystemWide&&) noexcept = default;

    const T& operator[](NumaReplicatedAccessToken) const { return *instance; }
    const T& operator*() const { return *instance; }
    const T* operator->() const { return instance.get(); }

    void on_numa_config_changed() {}

   private:
    std::unique_ptr<T> instance;
};

struct OptionalThreadToNumaNodeBinder {
    OptionalThreadToNumaNodeBinder() = default;
    explicit OptionalThreadToNumaNodeBinder(NumaIndex) {}
    NumaReplicatedAccessToken operator()() const { return {}; }
};

}  // namespace Stockfish

#endif
