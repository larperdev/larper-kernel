#include <cstdint>

#include "bitboard.h"
#include "movegen.h"
#include "position.h"

extern "C" int printf(const char *format, ...);

using namespace Stockfish;

static unsigned long long perft(Position &position, int depth) {
    if (depth == 0)
        return 1;
    MoveList<ALL> moves(position);
    if (depth == 1)
        return moves.size();
    unsigned long long nodes = 0;
    for (Move move : moves) {
        position.do_move(move);
        nodes += perft(position, depth - 1);
        position.undo_move(move);
    }
    return nodes;
}

int main() {
    Position *position = new Position();
    position->set_start();
    printf("stockfish core perft\n");
    for (int depth = 1; depth <= 4; ++depth)
        printf("perft %d = %u\n", depth, (unsigned int)perft(*position, depth));
    return 0;
}
