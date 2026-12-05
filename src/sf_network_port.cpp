// Real NNUE network support for the larper Stockfish port.
// Loads the Stockfish .nnue file from a memory buffer and evaluates positions.

#include <algorithm>
#include <cstdint>
#include <cstring>

#include "nnue/network.h"
#include "nnue/nnue_accumulator.h"
#include "nnue/nnue_common.h"
#include "position.h"
#include "types.h"

namespace Stockfish::Eval::NNUE {

namespace {

template<typename T>
bool read_component(NetStream& stream, T& reference) {
    const u32 header = read_little_endian<u32>(stream);
    if (header != T::get_hash_value())
        return false;
    return reference.read_parameters(stream);
}

}  // namespace

void Network::initialize() { initialized = true; }

bool Network::load_memory(const u8* data, usize size) {
    NetStream stream(data, size);
    initialize();

    const u32 version = read_little_endian<u32>(stream);
    const u32 modelHash = read_little_endian<u32>(stream);
    const u32 descriptionLength = read_little_endian<u32>(stream);
    if (version != Version || modelHash != hash || !stream.skip(descriptionLength))
        return false;
    if (read_little_endian<u32>(stream) != LayerStackTableHash
        || read_little_endian<u32>(stream) != RawLayerStacks)
        return false;

    storedLayerStacks = read_little_endian<u32>(stream);
    if (storedLayerStacks == 0 || storedLayerStacks > LayerStacks)
        return false;
    for (u16& fallback : layerStackFallback)
        if ((fallback = read_little_endian<u16>(stream)) >= RawLayerStacks)
            return false;

    IndexType stored = 0;
    for (IndexType s = 0; s < RawLayerStacks; ++s)
        if (layerStackFallback[s] == s)
            layerStackIndex[s] = u16(stored++);
    if (stored != storedLayerStacks)
        return false;
    for (IndexType s = 0; s < RawLayerStacks; ++s) {
        const u16 fallback = layerStackFallback[s];
        if (layerStackFallback[fallback] != fallback)
            return false;
        layerStackIndex[s] = layerStackIndex[fallback];
    }

    if (!read_component(stream, featureTransformer))
        return false;
    for (usize i = 0; i < storedLayerStacks; ++i)
        if (!read_component(stream, network[i]))
            return false;

    return !stream.fail() && stream.position() == size;
}

int Network::layer_stack(const Position& pos) const {
    const Color sideToMove = pos.side_to_move();
    const int   band       = (pos.count<ALL_PIECES>() - 1) / 4;
    const int   queens =
      2 * bool(pos.pieces(sideToMove, QUEEN)) + bool(pos.pieces(~sideToMove, QUEEN));

    constexpr Bitboard QueenSide = FileABB | FileBBB | FileCBB | FileDBB;
    const Bitboard     pawns     = pos.pieces(PAWN);
    const int          layout =
      !pawns ? 2 : (pawns & QueenSide) && (pawns & ~QueenSide) ? 0 : 1;
    const auto officers = [&](Color color) {
        return popcount(pos.pieces(color) & ~pos.pieces(PAWN, KING));
    };
    const bool many = std::max(officers(WHITE), officers(BLACK)) >= 2;
    return layerStackIndex[((band * 4 + queens) * 3 + layout) * 2 + many];
}

Value Network::evaluate(const Position&    pos,
                        AccumulatorStack&  accumulatorStack,
                        AccumulatorCaches& cache) const {
    constexpr u64 alignment = CacheLineSize;
    alignas(alignment) TransformedFeatureType
      transformedFeatures[FeatureTransformer::BufferSize];

    NNZInfo<L1> nnzInfo;
    const int   bucket = layer_stack(pos);
    featureTransformer.transform(pos, accumulatorStack, cache, transformedFeatures, nnzInfo);
    const auto positional = network[bucket].propagate(transformedFeatures, nnzInfo);
    return static_cast<Value>(positional / OutputScale);
}

}  // namespace Stockfish::Eval::NNUE

namespace Stockfish {

Value Eval::evaluate(const Eval::NNUE::Network&     network,
                     const Position&                pos,
                     Eval::NNUE::AccumulatorStack&  accumulators,
                     Eval::NNUE::AccumulatorCaches& caches) {
    Value v = network.evaluate(pos, accumulators, caches);
    const int material = 521 * int(pos.count<PAWN>()) + pos.non_pawn_material();
    v += i64(material) * v / 90649;
    v -= v * pos.rule50_count() / 189;
    return std::clamp(v, VALUE_TB_LOSS_IN_MAX_PLY + 1, VALUE_TB_WIN_IN_MAX_PLY - 1);
}

}  // namespace Stockfish
