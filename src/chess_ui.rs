//! Original pixel-art chess board, legal move generator, and small level engine.
//!
//! The board is indexed 0..63 with 0 = a8 and 63 = h1.  Pieces are encoded as
//! color (8 = white, 0 = black) OR type (1..6).  This module is UI-agnostic; the
//! desktop draws its window chrome and calls `draw`/`click`.

use crate::Screen;

pub const CHESS_WIDTH: usize = 360;
pub const CHESS_HEIGHT: usize = 448;
pub const BOARD_X: usize = 20;
pub const BOARD_Y: usize = 60;
pub const BOARD_SIZE: usize = 320;
pub const SQUARE: usize = 40;
pub const NEW_BUTTON: (usize, usize, usize, usize) = (10, 30, 48, 20);
pub const LEVEL_BUTTON: (usize, usize, usize, usize) = (64, 30, 48, 20);
pub const STATUS_Y: usize = 408;

const LIGHT_SQUARE: u32 = 0xF0D9B5;
const DARK_SQUARE: u32 = 0xB58863;
const HIGHLIGHT_LAST: u32 = 0xE8C86A;
const HIGHLIGHT_SELECTED: u32 = 0x30A040;
const HIGHLIGHT_TARGET: u32 = 0x2860B0;
const HIGHLIGHT_CHECK: u32 = 0xC03030;
const PIECE_WHITE: u32 = 0xF8F8F0;
const PIECE_BLACK: u32 = 0x181818;
const SHADOW_WHITE: u32 = 0x101010;
const SHADOW_BLACK: u32 = 0xF0F0F0;

pub const PAWN: u8 = 1;
pub const KNIGHT: u8 = 2;
pub const BISHOP: u8 = 3;
pub const ROOK: u8 = 4;
pub const QUEEN: u8 = 5;
pub const KING: u8 = 6;
pub const WHITE: u8 = 8;
pub const BLACK: u8 = 0;

const FLAG_EP: u8 = 1;
const FLAG_CASTLE: u8 = 2;
const FLAG_DOUBLE: u8 = 4;
const EMPTY: u8 = 0;
const INF: i32 = 1_000_000;
const MATE: i32 = 30_000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Move {
    from: u8,
    to: u8,
    promo: u8,
    flags: u8,
}

impl Move {
    const fn empty() -> Self {
        Self {
            from: 0,
            to: 0,
            promo: 0,
            flags: 0,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Position {
    pub board: [u8; 64],
    pub side: u8,
    pub castling: u8,
    pub ep: i8,
    pub halfmove: u16,
    pub fullmove: u16,
}

impl Position {
    pub fn start() -> Self {
        let mut board = [EMPTY; 64];
        let back = [ROOK, KNIGHT, BISHOP, QUEEN, KING, BISHOP, KNIGHT, ROOK];
        for index in 0..8 {
            board[index] = back[index];
            board[8 + index] = PAWN;
            board[48 + index] = WHITE | PAWN;
            board[56 + index] = WHITE | back[index];
        }
        Self {
            board,
            side: WHITE,
            castling: 0x0F,
            ep: -1,
            halfmove: 0,
            fullmove: 1,
        }
    }

    fn color(piece: u8) -> u8 {
        piece & WHITE
    }

    fn kind(piece: u8) -> u8 {
        piece & 7
    }

    fn file(square: u8) -> i32 {
        (square & 7) as i32
    }

    fn rank(square: u8) -> i32 {
        (square >> 3) as i32
    }

    fn square(file: i32, rank: i32) -> u8 {
        (rank * 8 + file) as u8
    }

    fn on_board(file: i32, rank: i32) -> bool {
        (0..8).contains(&file) && (0..8).contains(&rank)
    }

    fn push(list: &mut [Move; 128], count: &mut usize, mv: Move) {
        if *count < list.len() {
            list[*count] = mv;
            *count += 1;
        }
    }

    fn gen_pseudo(&self, list: &mut [Move; 128]) -> usize {
        let mut count = 0;
        for from in 0..64u8 {
            let piece = self.board[from as usize];
            if piece == EMPTY || Self::color(piece) != self.side {
                continue;
            }
            let file = Self::file(from);
            let rank = Self::rank(from);
            match Self::kind(piece) {
                PAWN => {
                    let dir = if self.side == WHITE { -1 } else { 1 };
                    let start_rank = if self.side == WHITE { 6 } else { 1 };
                    let promote_rank = if self.side == WHITE { 0 } else { 7 };
                    let one = rank + dir;
                    if Self::on_board(file, one) {
                        let to = Self::square(file, one);
                        if self.board[to as usize] == EMPTY {
                            if one == promote_rank {
                                Self::push(list, &mut count, Move { from, to, promo: QUEEN, flags: 0 });
                            } else {
                                Self::push(list, &mut count, Move { from, to, promo: 0, flags: 0 });
                                let two = rank + dir * 2;
                                if rank == start_rank && Self::on_board(file, two) {
                                    let double = Self::square(file, two);
                                    if self.board[double as usize] == EMPTY {
                                        Self::push(
                                            list,
                                            &mut count,
                                            Move { from, to: double, promo: 0, flags: FLAG_DOUBLE },
                                        );
                                    }
                                }
                            }
                        }
                    }
                    for delta in [-1, 1] {
                        let capture_file = file + delta;
                        if !Self::on_board(capture_file, one) {
                            continue;
                        }
                        let to = Self::square(capture_file, one);
                        let target = self.board[to as usize];
                        if target != EMPTY && Self::color(target) != self.side {
                            if one == promote_rank {
                                Self::push(list, &mut count, Move { from, to, promo: QUEEN, flags: 0 });
                            } else {
                                Self::push(list, &mut count, Move { from, to, promo: 0, flags: 0 });
                            }
                        } else if target == EMPTY && self.ep == to as i8 {
                            Self::push(list, &mut count, Move { from, to, promo: 0, flags: FLAG_EP });
                        }
                    }
                }
                KNIGHT => {
                    for &(df, dr) in &[
                        (-2, -1), (-2, 1), (-1, -2), (-1, 2),
                        (1, -2), (1, 2), (2, -1), (2, 1),
                    ] {
                        let nf = file + df;
                        let nr = rank + dr;
                        if !Self::on_board(nf, nr) {
                            continue;
                        }
                        let to = Self::square(nf, nr);
                        let target = self.board[to as usize];
                        if target == EMPTY || Self::color(target) != self.side {
                            Self::push(list, &mut count, Move { from, to, promo: 0, flags: 0 });
                        }
                    }
                }
                BISHOP | ROOK | QUEEN => {
                    let directions: &[(i32, i32)] = match Self::kind(piece) {
                        BISHOP => &[(-1, -1), (-1, 1), (1, -1), (1, 1)],
                        ROOK => &[(-1, 0), (1, 0), (0, -1), (0, 1)],
                        _ => &[
                            (-1, -1), (-1, 1), (1, -1), (1, 1),
                            (-1, 0), (1, 0), (0, -1), (0, 1),
                        ],
                    };
                    for &(df, dr) in directions {
                        let mut nf = file + df;
                        let mut nr = rank + dr;
                        while Self::on_board(nf, nr) {
                            let to = Self::square(nf, nr);
                            let target = self.board[to as usize];
                            if target == EMPTY {
                                Self::push(list, &mut count, Move { from, to, promo: 0, flags: 0 });
                            } else {
                                if Self::color(target) != self.side {
                                    Self::push(list, &mut count, Move { from, to, promo: 0, flags: 0 });
                                }
                                break;
                            }
                            nf += df;
                            nr += dr;
                        }
                    }
                }
                KING => {
                    for &(df, dr) in &[
                        (-1, -1), (-1, 0), (-1, 1), (0, -1),
                        (0, 1), (1, -1), (1, 0), (1, 1),
                    ] {
                        let nf = file + df;
                        let nr = rank + dr;
                        if !Self::on_board(nf, nr) {
                            continue;
                        }
                        let to = Self::square(nf, nr);
                        let target = self.board[to as usize];
                        if target == EMPTY || Self::color(target) != self.side {
                            Self::push(list, &mut count, Move { from, to, promo: 0, flags: 0 });
                        }
                    }
                    if self.side == WHITE && from == 60 {
                        if self.castling & 1 != 0
                            && self.board[61] == EMPTY
                            && self.board[62] == EMPTY
                            && !self.attacked(60, BLACK)
                            && !self.attacked(61, BLACK)
                            && !self.attacked(62, BLACK)
                        {
                            Self::push(list, &mut count, Move { from, to: 62, promo: 0, flags: FLAG_CASTLE });
                        }
                        if self.castling & 2 != 0
                            && self.board[59] == EMPTY
                            && self.board[58] == EMPTY
                            && self.board[57] == EMPTY
                            && !self.attacked(60, BLACK)
                            && !self.attacked(59, BLACK)
                            && !self.attacked(58, BLACK)
                        {
                            Self::push(list, &mut count, Move { from, to: 58, promo: 0, flags: FLAG_CASTLE });
                        }
                    } else if self.side == BLACK && from == 4 {
                        if self.castling & 4 != 0
                            && self.board[5] == EMPTY
                            && self.board[6] == EMPTY
                            && !self.attacked(4, WHITE)
                            && !self.attacked(5, WHITE)
                            && !self.attacked(6, WHITE)
                        {
                            Self::push(list, &mut count, Move { from, to: 6, promo: 0, flags: FLAG_CASTLE });
                        }
                        if self.castling & 8 != 0
                            && self.board[1] == EMPTY
                            && self.board[2] == EMPTY
                            && self.board[3] == EMPTY
                            && !self.attacked(4, WHITE)
                            && !self.attacked(3, WHITE)
                            && !self.attacked(2, WHITE)
                        {
                            Self::push(list, &mut count, Move { from, to: 2, promo: 0, flags: FLAG_CASTLE });
                        }
                    }
                }
                _ => {}
            }
        }
        count
    }

    pub fn attacked(&self, square: u8, by: u8) -> bool {
        let file = Self::file(square);
        let rank = Self::rank(square);

        // Pawns attack from one rank behind (white below, black above).
        let pawn_rank = if by == WHITE { rank + 1 } else { rank - 1 };
        for df in [-1, 1] {
            let pf = file + df;
            if Self::on_board(pf, pawn_rank) {
                let piece = self.board[Self::square(pf, pawn_rank) as usize];
                if piece == by | PAWN {
                    return true;
                }
            }
        }

        for &(df, dr) in &[
            (-2, -1), (-2, 1), (-1, -2), (-1, 2),
            (1, -2), (1, 2), (2, -1), (2, 1),
        ] {
            let nf = file + df;
            let nr = rank + dr;
            if Self::on_board(nf, nr) {
                let piece = self.board[Self::square(nf, nr) as usize];
                if piece == by | KNIGHT {
                    return true;
                }
            }
        }

        for &(df, dr) in &[
            (-1, -1), (-1, 0), (-1, 1), (0, -1),
            (0, 1), (1, -1), (1, 0), (1, 1),
        ] {
            let nf = file + df;
            let nr = rank + dr;
            if Self::on_board(nf, nr) {
                let piece = self.board[Self::square(nf, nr) as usize];
                if piece == by | KING {
                    return true;
                }
            }
        }

        for &(df, dr, diagonal) in &[
            (-1, -1, true), (-1, 1, true), (1, -1, true), (1, 1, true),
            (-1, 0, false), (1, 0, false), (0, -1, false), (0, 1, false),
        ] {
            let mut nf = file + df;
            let mut nr = rank + dr;
            while Self::on_board(nf, nr) {
                let piece = self.board[Self::square(nf, nr) as usize];
                if piece != EMPTY {
                    if Self::color(piece) == by {
                        let kind = Position::kind(piece);
                        if kind == QUEEN || (diagonal && kind == BISHOP) || (!diagonal && kind == ROOK)
                        {
                            return true;
                        }
                    }
                    break;
                }
                nf += df;
                nr += dr;
            }
        }
        false
    }

    pub fn king_square(&self, side: u8) -> Option<u8> {
        for square in 0..64u8 {
            if self.board[square as usize] == side | KING {
                return Some(square);
            }
        }
        None
    }

    pub fn in_check(&self, side: u8) -> bool {
        if let Some(king) = self.king_square(side) {
            self.attacked(king, side ^ WHITE)
        } else {
            false
        }
    }

    pub fn legal_moves(&self, list: &mut [Move; 128]) -> usize {
        let mut pseudo = [Move::empty(); 128];
        let count = self.gen_pseudo(&mut pseudo);
        let mut legal = 0;
        for index in 0..count {
            let child = self.apply(&pseudo[index]);
            if !child.in_check(self.side) {
                list[legal] = pseudo[index];
                legal += 1;
            }
        }
        legal
    }

    pub fn apply(&self, mv: &Move) -> Self {
        let mut next = *self;
        let piece = self.board[mv.from as usize];
        let color = Self::color(piece);
        let kind = Self::kind(piece);
        let captured = self.board[mv.to as usize];
        next.board[mv.from as usize] = EMPTY;

        if mv.flags & FLAG_EP != 0 {
            let captured_square = if color == WHITE { mv.to + 8 } else { mv.to - 8 };
            next.board[captured_square as usize] = EMPTY;
        }

        next.board[mv.to as usize] = if mv.promo != 0 { color | mv.promo } else { piece };

        if mv.flags & FLAG_CASTLE != 0 {
            let (rook_from, rook_to) = match mv.to {
                62 => (63, 61),
                58 => (56, 59),
                6 => (7, 5),
                2 => (0, 3),
                _ => (0, 0),
            };
            if rook_from != rook_to {
                next.board[rook_to as usize] = next.board[rook_from as usize];
                next.board[rook_from as usize] = EMPTY;
            }
        }

        if kind == KING {
            if color == WHITE {
                next.castling &= !3;
            } else {
                next.castling &= !12;
            }
        }
        if kind == ROOK {
            match mv.from {
                63 => next.castling &= !1,
                56 => next.castling &= !2,
                7 => next.castling &= !4,
                0 => next.castling &= !8,
                _ => {}
            }
        }
        if captured != EMPTY && Self::kind(captured) == ROOK {
            match mv.to {
                63 => next.castling &= !1,
                56 => next.castling &= !2,
                7 => next.castling &= !4,
                0 => next.castling &= !8,
                _ => {}
            }
        }

        if kind == PAWN && (mv.to as i32 - mv.from as i32).abs() == 16 {
            next.ep = ((mv.from as i32 + mv.to as i32) / 2) as i8;
        } else {
            next.ep = -1;
        }

        if kind == PAWN || captured != EMPTY || mv.flags & FLAG_EP != 0 {
            next.halfmove = 0;
        } else {
            next.halfmove = next.halfmove.saturating_add(1);
        }
        if self.side == BLACK {
            next.fullmove = next.fullmove.saturating_add(1);
        }
        next.side ^= WHITE;
        next
    }


}

const VALUES: [i32; 7] = [0, 100, 320, 330, 500, 900, 20000];

const PAWN_PST: [i32; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0,
    50, 50, 50, 50, 50, 50, 50, 50,
    10, 10, 20, 30, 30, 20, 10, 10,
    5, 5, 10, 25, 25, 10, 5, 5,
    0, 0, 0, 20, 20, 0, 0, 0,
    5, -5, -10, 0, 0, -10, -5, 5,
    5, 10, 10, -20, -20, 10, 10, 5,
    0, 0, 0, 0, 0, 0, 0, 0,
];
const KNIGHT_PST: [i32; 64] = [
    -50, -40, -30, -30, -30, -30, -40, -50,
    -40, -20, 0, 0, 0, 0, -20, -40,
    -30, 0, 10, 15, 15, 10, 0, -30,
    -30, 5, 15, 20, 20, 15, 5, -30,
    -30, 0, 15, 20, 20, 15, 0, -30,
    -30, 5, 10, 15, 15, 10, 5, -30,
    -40, -20, 0, 5, 5, 0, -20, -40,
    -50, -40, -30, -30, -30, -30, -40, -50,
];
const BISHOP_PST: [i32; 64] = [
    -20, -10, -10, -10, -10, -10, -10, -20,
    -10, 0, 0, 0, 0, 0, 0, -10,
    -10, 0, 5, 10, 10, 5, 0, -10,
    -10, 5, 5, 10, 10, 5, 5, -10,
    -10, 0, 10, 10, 10, 10, 0, -10,
    -10, 10, 10, 10, 10, 10, 10, -10,
    -10, 5, 0, 0, 0, 0, 5, -10,
    -20, -10, -10, -10, -10, -10, -10, -20,
];
const ROOK_PST: [i32; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0,
    5, 10, 10, 10, 10, 10, 10, 5,
    -5, 0, 0, 0, 0, 0, 0, -5,
    -5, 0, 0, 0, 0, 0, 0, -5,
    -5, 0, 0, 0, 0, 0, 0, -5,
    -5, 0, 0, 0, 0, 0, 0, -5,
    -5, 0, 0, 0, 0, 0, 0, -5,
    0, 0, 0, 5, 5, 0, 0, 0,
];
const QUEEN_PST: [i32; 64] = [
    -20, -10, -10, -5, -5, -10, -10, -20,
    -10, 0, 0, 0, 0, 0, 0, -10,
    -10, 0, 5, 5, 5, 5, 0, -10,
    -5, 0, 5, 5, 5, 5, 0, -5,
    0, 0, 5, 5, 5, 5, 0, -5,
    -10, 5, 5, 5, 5, 5, 0, -10,
    -10, 0, 5, 0, 0, 0, 0, -10,
    -20, -10, -10, -5, -5, -10, -10, -20,
];
const KING_PST: [i32; 64] = [
    -30, -40, -40, -50, -50, -40, -40, -30,
    -30, -40, -40, -50, -50, -40, -40, -30,
    -30, -40, -40, -50, -50, -40, -40, -30,
    -30, -40, -40, -50, -50, -40, -40, -30,
    -20, -30, -30, -40, -40, -30, -30, -20,
    -10, -20, -20, -20, -20, -20, -20, -10,
    20, 20, 0, 0, 0, 0, 20, 20,
    20, 30, 10, 0, 0, 10, 30, 20,
];

fn pst(kind: u8) -> &'static [i32; 64] {
    match kind {
        PAWN => &PAWN_PST,
        KNIGHT => &KNIGHT_PST,
        BISHOP => &BISHOP_PST,
        ROOK => &ROOK_PST,
        QUEEN => &QUEEN_PST,
        _ => &KING_PST,
    }
}

fn evaluate_white(position: &Position) -> i32 {
    let mut score = 0;
    for square in 0..64usize {
        let piece = position.board[square];
        if piece == EMPTY {
            continue;
        }
        let kind = Position::kind(piece);
        let table_square = if Position::color(piece) == WHITE {
            square
        } else {
            square ^ 56
        };
        let value = VALUES[kind as usize] + pst(kind)[table_square];
        if Position::color(piece) == WHITE {
            score += value;
        } else {
            score -= value;
        }
    }
    score
}

fn evaluate_side(position: &Position) -> i32 {
    let score = evaluate_white(position);
    if position.side == WHITE {
        score
    } else {
        -score
    }
}

#[derive(Clone, Copy)]
pub struct ChessGame {
    position: Position,
    level: u8,
    selected: i8,
    targets: [u8; 32],
    target_count: usize,
    last_from: i8,
    last_to: i8,
    status: [u8; 48],
    status_len: usize,
    note: [u8; 48],
    note_len: usize,
    game_over: bool,
    nodes: u32,
    node_limit: u32,
    rng: u64,
}

impl ChessGame {
    pub fn new() -> Self {
        let seed = unsafe { crate::syscall(crate::SYS_TICKS, 0, 0, 0) };
        let mut game = Self {
            position: Position::start(),
            level: 3,
            selected: -1,
            targets: [0; 32],
            target_count: 0,
            last_from: -1,
            last_to: -1,
            status: [0; 48],
            status_len: 0,
            note: [0; 48],
            note_len: 0,
            game_over: false,
            nodes: 0,
            node_limit: 10_000,
            rng: seed | 1,
        };
        game.update_status();
        game
    }

    pub fn level(&self) -> u8 {
        self.level
    }

    pub fn status(&self) -> &[u8] {
        if self.note_len > 0 {
            &self.note[..self.note_len]
        } else {
            &self.status[..self.status_len]
        }
    }

    pub fn set_note(&mut self, text: &[u8]) {
        let length = text.len().min(self.note.len());
        self.note[..length].copy_from_slice(&text[..length]);
        self.note_len = length;
    }

    pub fn clear_note(&mut self) {
        self.note_len = 0;
    }

    pub fn side(&self) -> u8 {
        self.position.side
    }

    pub fn is_over(&self) -> bool {
        self.game_over
    }

    pub fn search_depth(&self) -> u8 {
        match self.level {
            1 => 1,
            2 => 2,
            3 => 4,
            4 => 6,
            5 => 8,
            6 => 10,
            7 => 12,
            _ => 14,
        }
    }

    /// Per-move search budget in milliseconds.  Combined with the depth cap
    /// this keeps the UI responsive at every level.
    pub fn search_time_ms(&self) -> u32 {
        match self.level {
            1 => 50,
            2 => 100,
            3 => 200,
            4 => 350,
            5 => 600,
            6 => 1000,
            7 => 1800,
            _ => 3000,
        }
    }

    /// Render the current position as FEN into `out`, returning the length.
    pub fn fen(&self, out: &mut [u8]) -> usize {
        let mut length = 0;
        for rank in 0..8 {
            let mut empty = 0;
            for file in 0..8 {
                let piece = self.position.board[rank * 8 + file];
                if piece == EMPTY {
                    empty += 1;
                    continue;
                }
                if empty > 0 {
                    Self::put(out, &mut length, b'0' + empty);
                    empty = 0;
                }
                let kind = Position::kind(piece);
                let letter = match kind {
                    PAWN => b'p',
                    KNIGHT => b'n',
                    BISHOP => b'b',
                    ROOK => b'r',
                    QUEEN => b'q',
                    _ => b'k',
                };
                let letter = if Position::color(piece) == WHITE {
                    letter.to_ascii_uppercase()
                } else {
                    letter
                };
                Self::put(out, &mut length, letter);
            }
            if empty > 0 {
                Self::put(out, &mut length, b'0' + empty);
            }
            if rank < 7 {
                Self::put(out, &mut length, b'/');
            }
        }
        Self::put(out, &mut length, b' ');
        Self::put(
            out,
            &mut length,
            if self.position.side == WHITE {
                b'w'
            } else {
                b'b'
            },
        );
        Self::put(out, &mut length, b' ');
        let mut rights = 0;
        for (bit, letter) in [(1u8, b'K'), (2, b'Q'), (4, b'k'), (8, b'q')] {
            if self.position.castling & bit != 0 {
                Self::put(out, &mut length, letter);
                rights += 1;
            }
        }
        if rights == 0 {
            Self::put(out, &mut length, b'-');
        }
        Self::put(out, &mut length, b' ');
        if self.position.ep < 0 {
            Self::put(out, &mut length, b'-');
        } else {
            let square = self.position.ep as u8;
            Self::put(out, &mut length, b'a' + (square & 7));
            Self::put(out, &mut length, b'8' - (square >> 3));
        }
        Self::put(out, &mut length, b' ');
        Self::put_number(out, &mut length, self.position.halfmove as u32);
        Self::put(out, &mut length, b' ');
        Self::put_number(out, &mut length, self.position.fullmove as u32);
        length
    }

    fn put(out: &mut [u8], length: &mut usize, byte: u8) {
        if *length < out.len() {
            out[*length] = byte;
            *length += 1;
        }
    }

    fn put_number(out: &mut [u8], length: &mut usize, mut value: u32) {
        let mut digits = [0u8; 10];
        let mut count = 0;
        if value == 0 {
            Self::put(out, length, b'0');
            return;
        }
        while value > 0 && count < digits.len() {
            digits[count] = b'0' + (value % 10) as u8;
            value /= 10;
            count += 1;
        }
        while count > 0 {
            count -= 1;
            Self::put(out, length, digits[count]);
        }
    }

    /// Apply a UCI move such as `e2e4` or `e7e8q`.  Returns true if it was
    /// legal in the current position.
    pub fn apply_uci(&mut self, text: &[u8]) -> bool {
        if text.len() < 4 {
            return false;
        }
        let Some(from) = Self::parse_square(text[0], text[1]) else {
            return false;
        };
        let Some(to) = Self::parse_square(text[2], text[3]) else {
            return false;
        };
        let promo = if text.len() >= 5 {
            match text[4].to_ascii_lowercase() {
                b'n' => KNIGHT,
                b'b' => BISHOP,
                b'r' => ROOK,
                b'q' => QUEEN,
                _ => return false,
            }
        } else {
            0
        };
        let mut moves = [Move::empty(); 128];
        let count = self.position.legal_moves(&mut moves);
        for index in 0..count {
            let mv = moves[index];
            if mv.from != from || mv.to != to {
                continue;
            }
            if promo == 0 {
                if mv.promo != 0 && mv.promo != QUEEN {
                    continue;
                }
            } else if mv.promo != promo {
                continue;
            }
            self.position = self.position.apply(&mv);
            self.last_from = mv.from as i8;
            self.last_to = mv.to as i8;
            self.selected = -1;
            self.target_count = 0;
            self.update_status();
            return true;
        }
        false
    }

    /// Restore a position from FEN.  The board, side, castling, en-passant,
    /// and move counters are validated; the old position is kept on failure.
    pub fn apply_fen(&mut self, text: &[u8]) -> bool {
        let mut board = [EMPTY; 64];
        let mut rank = 0usize;
        let mut file = 0usize;
        let mut index = 0usize;

        while index < text.len() && text[index] != b' ' {
            let byte = text[index];
            if byte == b'/' {
                if file != 8 || rank >= 7 {
                    return false;
                }
                rank += 1;
                file = 0;
            } else if (b'1'..=b'8').contains(&byte) {
                file += (byte - b'0') as usize;
                if file > 8 {
                    return false;
                }
            } else {
                let piece = match byte {
                    b'P' => WHITE | PAWN,
                    b'N' => WHITE | KNIGHT,
                    b'B' => WHITE | BISHOP,
                    b'R' => WHITE | ROOK,
                    b'Q' => WHITE | QUEEN,
                    b'K' => WHITE | KING,
                    b'p' => PAWN,
                    b'n' => KNIGHT,
                    b'b' => BISHOP,
                    b'r' => ROOK,
                    b'q' => QUEEN,
                    b'k' => KING,
                    _ => return false,
                };
                if file >= 8 || rank >= 8 {
                    return false;
                }
                board[rank * 8 + file] = piece;
                file += 1;
            }
            index += 1;
        }
        if rank != 7 || file != 8 || index >= text.len() {
            return false;
        }
        index += 1;

        let side = if text.get(index) == Some(&b'w') {
            WHITE
        } else if text.get(index) == Some(&b'b') {
            BLACK
        } else {
            return false;
        };
        index += 1;
        if text.get(index) != Some(&b' ') {
            return false;
        }
        index += 1;

        let mut castling = 0u8;
        let castling_start = index;
        while index < text.len() && text[index] != b' ' {
            match text[index] {
                b'K' => castling |= 1,
                b'Q' => castling |= 2,
                b'k' => castling |= 4,
                b'q' => castling |= 8,
                b'-' => {}
                _ => return false,
            }
            index += 1;
        }
        if index == castling_start || index >= text.len() {
            return false;
        }
        index += 1;

        let mut ep = -1i8;
        if text.get(index) == Some(&b'-') {
            index += 1;
        } else {
            let Some(&file_byte) = text.get(index) else {
                return false;
            };
            let Some(&rank_byte) = text.get(index + 1) else {
                return false;
            };
            if !(b'a'..=b'h').contains(&file_byte) || !(b'1'..=b'8').contains(&rank_byte) {
                return false;
            }
            ep = ((b'8' - rank_byte) * 8 + (file_byte - b'a')) as i8;
            index += 2;
        }

        let mut halfmove = 0u16;
        if text.get(index) == Some(&b' ') {
            index += 1;
            let mut digits = false;
            while index < text.len() && text[index].is_ascii_digit() {
                halfmove = halfmove.saturating_mul(10).saturating_add((text[index] - b'0') as u16);
                digits = true;
                index += 1;
            }
            if !digits {
                return false;
            }
        }
        let mut fullmove = 0u16;
        if text.get(index) == Some(&b' ') {
            index += 1;
            let mut digits = false;
            while index < text.len() && text[index].is_ascii_digit() {
                fullmove = fullmove.saturating_mul(10).saturating_add((text[index] - b'0') as u16);
                digits = true;
                index += 1;
            }
            if !digits {
                return false;
            }
        }
        if index != text.len() {
            return false;
        }
        if fullmove == 0 {
            fullmove = 1;
        }

        let mut white_kings = 0;
        let mut black_kings = 0;
        for &piece in &board {
            if Position::kind(piece) == KING {
                if Position::color(piece) == WHITE {
                    white_kings += 1;
                } else {
                    black_kings += 1;
                }
            }
        }
        if white_kings != 1 || black_kings != 1 {
            return false;
        }
        if board[60] != WHITE | KING {
            castling &= !3;
        }
        if board[4] != KING {
            castling &= !12;
        }
        if board[63] != WHITE | ROOK {
            castling &= !1;
        }
        if board[56] != WHITE | ROOK {
            castling &= !2;
        }
        if board[7] != ROOK {
            castling &= !4;
        }
        if board[0] != ROOK {
            castling &= !8;
        }

        self.position = Position {
            board,
            side,
            castling,
            ep,
            halfmove,
            fullmove,
        };
        self.selected = -1;
        self.target_count = 0;
        self.last_from = -1;
        self.last_to = -1;
        self.game_over = false;
        self.note_len = 0;
        self.update_status();
        true
    }

    fn parse_square(file: u8, rank: u8) -> Option<u8> {
        if !(b'a'..=b'h').contains(&file) || !(b'1'..=b'8').contains(&rank) {
            return None;
        }
        Some((b'8' - rank) * 8 + (file - b'a'))
    }

    pub fn reset(&mut self) {
        self.position = Position::start();
        self.selected = -1;
        self.target_count = 0;
        self.last_from = -1;
        self.last_to = -1;
        self.game_over = false;
        self.note_len = 0;
        self.update_status();
    }

    pub fn next_level(&mut self) {
        self.level = if self.level >= 8 { 1 } else { self.level + 1 };
    }

    pub fn set_level(&mut self, level: u8) {
        self.level = level.clamp(1, 8);
    }

    fn set_status(&mut self, text: &[u8]) {
        let length = text.len().min(self.status.len());
        self.status[..length].copy_from_slice(&text[..length]);
        self.status_len = length;
    }

    fn update_status(&mut self) {
        let mut moves = [Move::empty(); 128];
        let count = self.position.legal_moves(&mut moves);
        if count == 0 {
            self.game_over = true;
            if self.position.in_check(self.position.side) {
                if self.position.side == WHITE {
                    self.set_status(b"Checkmate - black wins");
                } else {
                    self.set_status(b"Checkmate - white wins");
                }
            } else {
                self.set_status(b"Stalemate - draw");
            }
        } else if self.position.in_check(self.position.side) {
            if self.position.side == WHITE {
                self.set_status(b"Check - white to move");
            } else {
                self.set_status(b"Check - black to move");
            }
        } else if self.position.side == WHITE {
            self.set_status(b"White to move");
        } else {
            self.set_status(b"Black to move");
        }
    }

    fn select(&mut self, square: u8) {
        self.selected = square as i8;
        self.target_count = 0;
        let mut moves = [Move::empty(); 128];
        let count = self.position.legal_moves(&mut moves);
        for index in 0..count {
            if moves[index].from == square && self.target_count < self.targets.len() {
                self.targets[self.target_count] = moves[index].to;
                self.target_count += 1;
            }
        }
    }

    fn is_target(&self, square: u8) -> bool {
        self.targets[..self.target_count].contains(&square)
    }

    /// Handle a click on a board square.  Returns true if the board changed.
    pub fn click(&mut self, square: u8) -> bool {
        if self.game_over || self.position.side != WHITE {
            return false;
        }
        if self.selected >= 0 && self.is_target(square) {
            let from = self.selected as u8;
            let mut moves = [Move::empty(); 128];
            let count = self.position.legal_moves(&mut moves);
            for index in 0..count {
                if moves[index].from == from && moves[index].to == square {
                    let mv = moves[index];
                    self.position = self.position.apply(&mv);
                    self.last_from = mv.from as i8;
                    self.last_to = mv.to as i8;
                    self.selected = -1;
                    self.target_count = 0;
                    self.update_status();
                    return true;
                }
            }
            return false;
        }
        let piece = self.position.board[square as usize];
        if piece != EMPTY && Position::color(piece) == WHITE {
            self.select(square);
            true
        } else {
            self.selected = -1;
            self.target_count = 0;
            true
        }
    }

    fn random(&mut self, limit: usize) -> usize {
        self.rng = self
            .rng
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        ((self.rng >> 33) as usize) % limit.max(1)
    }

    /// Let the built-in engine play the current side to move.
    pub fn engine_play(&mut self) {
        self.engine_move();
    }

    fn engine_move(&mut self) {
        let mut moves = [Move::empty(); 128];
        let count = self.position.legal_moves(&mut moves);
        if count == 0 {
            self.update_status();
            return;
        }
        let chosen = if self.level <= 2 {
            if self.level == 2 {
                let mut captures = [Move::empty(); 128];
                let mut capture_count = 0;
                for index in 0..count {
                    if self.position.board[moves[index].to as usize] != EMPTY {
                        captures[capture_count] = moves[index];
                        capture_count += 1;
                    }
                }
                if capture_count > 0 {
                    captures[self.random(capture_count)]
                } else {
                    moves[self.random(count)]
                }
            } else {
                moves[self.random(count)]
            }
        } else {
            self.search(&moves[..count])
        };

        self.position = self.position.apply(&chosen);
        self.last_from = chosen.from as i8;
        self.last_to = chosen.to as i8;
        self.selected = -1;
        self.target_count = 0;
        self.update_status();
    }

    fn search(&mut self, moves: &[Move]) -> Move {
        let (depth, limit): (u8, u32) = match self.level {
            3 => (1, 2_000),
            4 => (2, 5_000),
            5 => (2, 12_000),
            6 => (3, 18_000),
            7 => (3, 30_000),
            _ => (4, 40_000),
        };
        self.node_limit = limit;
        self.nodes = 0;
        let mut best = moves[0];
        let mut best_score = -INF;
        let mut ordered = [Move::empty(); 128];
        ordered[..moves.len()].copy_from_slice(moves);
        order_moves(&self.position, &mut ordered[..moves.len()]);
        for mv in &ordered[..moves.len()] {
            let child = self.position.apply(mv);
            let score = -self.negamax(&child, depth.saturating_sub(1), -INF, INF, 1);
            if score > best_score {
                best_score = score;
                best = *mv;
            }
        }
        best
    }

    fn negamax(
        &mut self,
        position: &Position,
        depth: u8,
        mut alpha: i32,
        beta: i32,
        ply: u8,
    ) -> i32 {
        self.nodes = self.nodes.saturating_add(1);
        if depth == 0 || self.nodes >= self.node_limit {
            return evaluate_side(position);
        }
        let mut moves = [Move::empty(); 128];
        let count = position.legal_moves(&mut moves);
        if count == 0 {
            if position.in_check(position.side) {
                return -MATE + ply as i32;
            }
            return 0;
        }
        order_moves(position, &mut moves[..count]);
        let mut best = -INF;
        for mv in &moves[..count] {
            let child = position.apply(mv);
            let score = -self.negamax(&child, depth - 1, -beta, -alpha, ply + 1);
            if score > best {
                best = score;
            }
            if best > alpha {
                alpha = best;
            }
            if alpha >= beta {
                break;
            }
        }
        best
    }

    pub fn draw(&self, screen: &Screen, x: usize, y: usize) {
        screen.bevel(x.saturating_sub(2), y.saturating_sub(2), BOARD_SIZE + 4, BOARD_SIZE + 4, 0x404040, false);
        let check_square = if self.position.in_check(self.position.side) {
            self.position.king_square(self.position.side)
        } else {
            None
        };
        for row in 0..8usize {
            for column in 0..8usize {
                let square = (row * 8 + column) as u8;
                let px = x + column * SQUARE;
                let py = y + row * SQUARE;
                let base = if (row + column) % 2 == 0 {
                    LIGHT_SQUARE
                } else {
                    DARK_SQUARE
                };
                screen.fill(px, py, SQUARE, SQUARE, base);
                if self.last_from >= 0 && (square == self.last_from as u8 || square == self.last_to as u8) {
                    screen.fill(px, py, SQUARE, 2, HIGHLIGHT_LAST);
                    screen.fill(px, py + SQUARE - 2, SQUARE, 2, HIGHLIGHT_LAST);
                    screen.fill(px, py, 2, SQUARE, HIGHLIGHT_LAST);
                    screen.fill(px + SQUARE - 2, py, 2, SQUARE, HIGHLIGHT_LAST);
                }
                if self.selected >= 0 && square == self.selected as u8 {
                    screen.fill(px, py, SQUARE, 2, HIGHLIGHT_SELECTED);
                    screen.fill(px, py + SQUARE - 2, SQUARE, 2, HIGHLIGHT_SELECTED);
                    screen.fill(px, py, 2, SQUARE, HIGHLIGHT_SELECTED);
                    screen.fill(px + SQUARE - 2, py, 2, SQUARE, HIGHLIGHT_SELECTED);
                }
                if check_square == Some(square) {
                    screen.fill(px, py, SQUARE, 2, HIGHLIGHT_CHECK);
                    screen.fill(px, py + SQUARE - 2, SQUARE, 2, HIGHLIGHT_CHECK);
                    screen.fill(px, py, 2, SQUARE, HIGHLIGHT_CHECK);
                    screen.fill(px + SQUARE - 2, py, 2, SQUARE, HIGHLIGHT_CHECK);
                }
                if self.is_target(square) {
                    if self.position.board[square as usize] == EMPTY {
                        screen.fill(px + 17, py + 17, 6, 6, HIGHLIGHT_TARGET);
                    } else {
                        screen.fill(px, py, SQUARE, 2, HIGHLIGHT_TARGET);
                        screen.fill(px, py + SQUARE - 2, SQUARE, 2, HIGHLIGHT_TARGET);
                        screen.fill(px, py, 2, SQUARE, HIGHLIGHT_TARGET);
                        screen.fill(px + SQUARE - 2, py, 2, SQUARE, HIGHLIGHT_TARGET);
                    }
                }
                let piece = self.position.board[square as usize];
                if piece != EMPTY {
                    draw_piece(screen, piece, px + 4, py + 4);
                }
            }
        }
        let mut label = [0u8; 1];
        for column in 0..8usize {
            label[0] = b'a' + column as u8;
            screen.text(x + column * SQUARE + 16, y + BOARD_SIZE + 4, &label, 0x202020);
        }
        for row in 0..8usize {
            label[0] = b'8' - row as u8;
            screen.text(x.saturating_sub(14), y + row * SQUARE + 12, &label, 0x202020);
        }
    }
}

fn order_moves(position: &Position, moves: &mut [Move]) {
    for index in 1..moves.len() {
        let mv = moves[index];
        let score = move_score(position, &mv);
        let mut cursor = index;
        while cursor > 0 && move_score(position, &moves[cursor - 1]) < score {
            moves[cursor] = moves[cursor - 1];
            cursor -= 1;
        }
        moves[cursor] = mv;
    }
}

fn move_score(position: &Position, mv: &Move) -> i32 {
    if mv.promo != 0 {
        return 900;
    }
    let target = position.board[mv.to as usize];
    if target == EMPTY {
        return 0;
    }
    let attacker = position.board[mv.from as usize];
    VALUES[Position::kind(target) as usize] * 10 - VALUES[Position::kind(attacker) as usize]
}

fn draw_piece(screen: &Screen, piece: u8, x: usize, y: usize) {
    let bits = piece_bits(Position::kind(piece));
    let white = Position::color(piece) == WHITE;
    let fill = if white { PIECE_WHITE } else { PIECE_BLACK };
    let shadow = if white { SHADOW_WHITE } else { SHADOW_BLACK };
    for row in 0..16usize {
        for column in 0..16usize {
            if bits[row] & (0x8000 >> column) != 0 {
                screen.fill(x + column * 2 + 1, y + row * 2 + 1, 2, 2, shadow);
            }
        }
    }
    for row in 0..16usize {
        for column in 0..16usize {
            if bits[row] & (0x8000 >> column) != 0 {
                screen.fill(x + column * 2, y + row * 2, 2, 2, fill);
            }
        }
    }
}

fn piece_bits(kind: u8) -> &'static [u16; 16] {
    match kind {
        PAWN => &PAWN_BITS,
        KNIGHT => &KNIGHT_BITS,
        BISHOP => &BISHOP_BITS,
        ROOK => &ROOK_BITS,
        QUEEN => &QUEEN_BITS,
        _ => &KING_BITS,
    }
}

const PAWN_BITS: [u16; 16] = [
    0x0000, 0x0000, 0x0180, 0x03C0, 0x03C0, 0x0180, 0x0180, 0x03C0,
    0x07E0, 0x0FF0, 0x1FF8, 0x1FF8, 0x3FFC, 0x3FFC, 0x3FFC, 0x0000,
];
const KNIGHT_BITS: [u16; 16] = [
    0x0000, 0x0180, 0x03C0, 0x0FE0, 0x1FF0, 0x3FF0, 0x3FF0, 0x7FF8,
    0x7FF8, 0x3FF8, 0x1FF8, 0x0FF8, 0x0FFC, 0x1FFC, 0x3FFC, 0x0000,
];
const BISHOP_BITS: [u16; 16] = [
    0x0000, 0x0180, 0x03C0, 0x03C0, 0x07E0, 0x0FF0, 0x0FF0, 0x1FF8,
    0x1FF8, 0x0FF0, 0x07E0, 0x0FF0, 0x1FF8, 0x3FFC, 0x3FFC, 0x0000,
];
const ROOK_BITS: [u16; 16] = [
    0x0000, 0x0C30, 0x0C30, 0x0FF0, 0x0C30, 0x0C30, 0x0FF0, 0x0FF0,
    0x0C30, 0x0C30, 0x0FF0, 0x1FF8, 0x3FFC, 0x3FFC, 0x3FFC, 0x0000,
];
const QUEEN_BITS: [u16; 16] = [
    0x0000, 0x0C30, 0x1E78, 0x1E78, 0x1FF8, 0x1FF8, 0x1FF8, 0x0FF0,
    0x0FF0, 0x07E0, 0x07E0, 0x0FF0, 0x1FF8, 0x3FFC, 0x3FFC, 0x0000,
];
const KING_BITS: [u16; 16] = [
    0x0000, 0x0180, 0x03C0, 0x0180, 0x07E0, 0x0FF0, 0x1FF8, 0x1FF8,
    0x0FF0, 0x07E0, 0x07E0, 0x0FF0, 0x1FF8, 0x3FFC, 0x3FFC, 0x0000,
];
