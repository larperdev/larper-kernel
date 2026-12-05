// FEN parsing/output and position copying for the larper Stockfish port.

#include <cstddef>
#include <cstring>
#include <optional>
#include <string>

#include "position.h"
#include "types.h"

namespace Stockfish {

namespace {

char piece_char(Piece pc) {
    const char white[] = " PNBRQK";
    const char black[] = " pnbrqk";
    const int  type     = int(type_of(pc));
    return color_of(pc) == WHITE ? white[type] : black[type];
}

Piece piece_from_char(char c) {
    switch (c) {
    case 'P': return W_PAWN;
    case 'N': return W_KNIGHT;
    case 'B': return W_BISHOP;
    case 'R': return W_ROOK;
    case 'Q': return W_QUEEN;
    case 'K': return W_KING;
    case 'p': return B_PAWN;
    case 'n': return B_KNIGHT;
    case 'b': return B_BISHOP;
    case 'r': return B_ROOK;
    case 'q': return B_QUEEN;
    case 'k': return B_KING;
    default: return NO_PIECE;
    }
}

std::string next_field(const std::string& text, std::size_t& offset) {
    while (offset < text.size() && text[offset] == ' ')
        ++offset;
    const std::size_t start = offset;
    while (offset < text.size() && text[offset] != ' ')
        ++offset;
    return text.substr(start, offset - start);
}

void append_int(std::string& out, int value) {
    char buffer[16];
    int  length = 0;
    if (value == 0) {
        out += '0';
        return;
    }
    while (value > 0 && length < int(sizeof(buffer))) {
        buffer[length++] = char('0' + value % 10);
        value /= 10;
    }
    while (length > 0)
        out += buffer[--length];
}

int parse_int(const std::string& text, int fallback) {
    int value = 0;
    bool digits = false;
    for (char c : text) {
        if (c < '0' || c > '9')
            return fallback;
        value = value * 10 + (c - '0');
        digits = true;
    }
    return digits ? value : fallback;
}

}  // namespace

std::optional<PositionSetError> Position::set(const std::string& fenStr, bool isChess960) {
    std::memset(reinterpret_cast<char*>(this), 0, sizeof(Position));
    stateIdx  = 0;
    st        = &stateInfos[stateIdx];
    chess960  = isChess960;
    st->epSquare = SQ_NONE;

    std::size_t offset = 0;
    const std::string board    = next_field(fenStr, offset);
    const std::string side     = next_field(fenStr, offset);
    const std::string castling = next_field(fenStr, offset);
    const std::string ep       = next_field(fenStr, offset);
    const std::string halfmove = next_field(fenStr, offset);
    const std::string fullmove = next_field(fenStr, offset);

    if (board.empty() || side.empty() || castling.empty() || ep.empty())
        return PositionSetError("invalid FEN");

    int rank = 7;
    int file = 0;
    for (char c : board) {
        if (c == '/') {
            if (file != 8 || rank == 0)
                return PositionSetError("invalid FEN board");
            --rank;
            file = 0;
        } else if (c >= '1' && c <= '8') {
            file += c - '0';
            if (file > 8)
                return PositionSetError("invalid FEN board");
        } else {
            const Piece pc = piece_from_char(c);
            if (pc == NO_PIECE || file >= 8 || rank < 0)
                return PositionSetError("invalid FEN piece");
            put_piece(pc, make_square(File(file), Rank(rank)));
            ++file;
        }
    }
    if (rank != 0 || file != 8)
        return PositionSetError("invalid FEN board");

    sideToMove = side[0] == 'b' ? BLACK : WHITE;
    gamePly    = (parse_int(fullmove, 1) - 1) * 2 + (sideToMove == BLACK ? 1 : 0);
    st->rule50 = parse_int(halfmove, 0);

    if (ep != "-") {
        if (ep.size() != 2 || ep[0] < 'a' || ep[0] > 'h' || ep[1] < '1' || ep[1] > '8')
            return PositionSetError("invalid FEN en passant");
        st->epSquare = make_square(File(ep[0] - 'a'), Rank(ep[1] - '1'));
    }

    if (castling != "-") {
        for (char c : castling) {
            const Color color = (c == 'K' || c == 'Q') ? WHITE : BLACK;
            Square rook = SQ_NONE;
            if (chess960 && (c == 'K' || c == 'Q' || c == 'k' || c == 'q')) {
                const Square king = square<KING>(color);
                const int    step = (c == 'K' || c == 'k') ? 1 : -1;
                int          file = int(file_of(king)) + step;
                while (file >= 0 && file < 8) {
                    const Square candidate =
                      make_square(File(file), relative_rank(color, RANK_1));
                    if (piece_on(candidate) == make_piece(color, ROOK)) {
                        rook = candidate;
                        break;
                    }
                    file += step;
                }
            } else if (c == 'K' || c == 'k')
                rook = relative_square(color, SQ_H1);
            else if (c == 'Q' || c == 'q')
                rook = relative_square(color, SQ_A1);
            else if (chess960 && c >= 'A' && c <= 'H')
                rook = make_square(File(c - 'A'), relative_rank(color, RANK_1));
            else if (chess960 && c >= 'a' && c <= 'h')
                rook = make_square(File(c - 'a'), relative_rank(color, RANK_1));
            else
                return PositionSetError("invalid FEN castling");

            if (rook != SQ_NONE && piece_on(rook) == make_piece(color, ROOK))
                set_castling_right(color, rook);
        }
    }

    set_state();
    return std::nullopt;
}

std::optional<PositionSetError> Position::set(const std::string& code, Color c) {
    (void) c;
    return set(code, false);
}

std::string Position::fen() const {
    std::string out;
    for (int rank = 7; rank >= 0; --rank) {
        int empty = 0;
        for (int file = 0; file < 8; ++file) {
            const Piece pc = piece_on(make_square(File(file), Rank(rank)));
            if (pc == NO_PIECE) {
                ++empty;
                continue;
            }
            if (empty) {
                out += char('0' + empty);
                empty = 0;
            }
            out += piece_char(pc);
        }
        if (empty)
            out += char('0' + empty);
        if (rank)
            out += '/';
    }

    out += sideToMove == WHITE ? " w " : " b ";

    std::string rights;
    if (st->castlingRights & WHITE_OO)
        rights += 'K';
    if (st->castlingRights & WHITE_OOO)
        rights += 'Q';
    if (st->castlingRights & BLACK_OO)
        rights += 'k';
    if (st->castlingRights & BLACK_OOO)
        rights += 'q';
    out += rights.empty() ? "-" : rights;

    out += ' ';
    if (st->epSquare == SQ_NONE)
        out += '-';
    else {
        out += char('a' + int(file_of(st->epSquare)));
        out += char('1' + int(rank_of(st->epSquare)));
    }

    out += ' ';
    append_int(out, st->rule50);
    out += ' ';
    append_int(out, 1 + gamePly / 2);
    return out;
}

void Position::copy_from(const Position& other) {
    std::memcpy(reinterpret_cast<char*>(this), reinterpret_cast<const char*>(&other),
                sizeof(Position));
    st = &stateInfos[stateIdx];
}

}  // namespace Stockfish
