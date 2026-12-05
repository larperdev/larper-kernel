# Stockfish (GPLv3)

This directory contains a vendored subset of the official Stockfish source
(https://github.com/official-stockfish/Stockfish) used by the Larper kernel's
portable C++ app runtime.

Stockfish is free software under the GNU General Public License version 3.
See `Copying.txt`.

The port adds `Position::set_start()` in `src/position.cpp` so the engine can
initialize the standard position without FEN/sstream/UCI.  The kernel builds
only the single-threaded move-generation core for now; UCI, threads, NNUE, and
the full search are not linked yet.
