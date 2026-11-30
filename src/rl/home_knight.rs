//! **相手の初期配置の桂の居場所**（エンコーダ v8 の `home_knights`、2026-11-30）。
//!
//! 相手の桂は初期配置の 2一・8一（手番側から見た正規化座標。以下同じ）から、前へ2段・横へ1筋ずつしか跳べない。
//! 2一の桂は {2一, 1三, 3三, 2五, 4五}（8一の桂は {8一, 9三, 7三, 8五, 6五}）を出るには、2五か4五から
//! **1七・3七・5七**（8一の桂は 9七・7七・5七）のどれかへ跳ぶしかない。跳んだ先に自駒がいれば駒を取るので
//! 「そのマスで自駒を取られた」と観測に出る。そこで、相手の手番ごとに「その桂が跳べたマス」を自駒の配置と
//! 観測から1手ずつ追い、枠の中でいうるマスと、枠を出たかもしれないか・自分が取ったかもしれないかを持つ。
//!
//! 使う事実はすべて自分側の完全既知情報と観測（**真の桂を落とさない**ことが命。`deduce.rs` と同じ方針）:
//! - 相手の1手で動くのは1枚だけ。相手が駒を取った手なら、動いた駒は取ったマスにいる（桂が動けたのはそのマスへだけ）。
//!   駒を取らない手なら、桂が跳べたのは自駒のいないマスだけ
//! - 1三・3三（8一の桂は 9三・7三）には相手の初期配置の歩がいて、その歩が前へ出るまで桂はそこへ跳べない。歩が出るのにも
//!   相手の1手が要る（歩が 1四・3四 へ出るのは、そこに自駒がいなければ駒を取らない手で、いれば取る手）。歩は戻れない。
//!   歩以外の相手の駒がそのマスへ来て塞ぐことは見ない（候補が広いぶんには健全）
//! - 自分の手が受理されたら、行き先と飛び駒の通り道のマスに相手の駒はいなかった（取った場合を除く）。取った駒が
//!   桂でなければ、そのマスに桂はいなかった
//! - 王手を受けていない手番・受理された自分の手の後は、自玉に桂の跳びで利くマスに桂はいない
//! - 自分が桂を取ったとき、取ったマスにいうる桂が1枚だけ（2つの桂のどちらか、または相手が打った桂）なら、その桂は
//!   盤から消えた。相手が打った桂は、自分の桂（成桂を含む）を取られたことがあるときだけありうる（打った桂は盤上の
//!   どこへでも置けるので、それ以後は「どちらの桂か」を決めない）。2つの枠は重ならないので、枠を出たかもしれない桂が
//!   いなければ、取った枠の桂だと決まる。成桂は金と同じに動けて枠へ戻れるし、取ると桂と通知されるので、
//!   枠を出たかもしれない桂も候補に数える。ただし枠を出てからの相手の手数で届くマスに限る（[`steps_back`]）
//!
//! 状態は桂1枚ごとに「(桂の居場所, 枠の2つの歩がまだ初期配置にいるか)」のありうる組の集合で持つ（居場所は枠の5マス・
//! 枠を出てからの手数・取られた）。
use std::collections::HashSet;

use crate::board::{Coord, parse_usi_square};
use crate::model::GameModel;
use crate::observation::{Observation, ObservationLog};
use crate::protocol::{Color, Role};
use crate::rl::action::normalize;
use crate::shogi::{ShogiMove, parse_usi, unpromote_role};

/// 2つの桂の枠（正規化座標。[0] が 2一の桂、[1] が 8一の桂）。各枠の先頭が初期配置
pub const HOME_SETS: [[Coord; 5]; 2] = [
    [c(2, 1), c(1, 3), c(3, 3), c(2, 5), c(4, 5)],
    [c(8, 1), c(9, 3), c(7, 3), c(8, 5), c(6, 5)],
];
/// 各桂の跳び先を塞ぐ相手の初期配置の歩（`HOME_SETS` の 1・2番目のマス）
const PAWNS: [[Coord; 2]; 2] = [[c(1, 3), c(3, 3)], [c(9, 3), c(7, 3)]];

const fn c(file: i8, rank: i8) -> Coord {
    Coord { file, rank }
}

/// 相手の桂（正規化座標で下＝段が増える向きへ跳ぶ）が `s` から跳べるマス
fn knight_targets(s: Coord) -> impl Iterator<Item = Coord> {
    [c(s.file - 1, s.rank + 2), c(s.file + 1, s.rank + 2)]
        .into_iter()
        .filter(|t| (1..=9).contains(&t.file) && (1..=9).contains(&t.rank))
}

/// 相手の桂が `s` にいたら自玉 `king` に利くか
fn attacks_king(s: Coord, king: Coord) -> bool {
    knight_targets(s).any(|t| t == king)
}

/// 枠を出てからの相手の手数をここで数えるのをやめる（どのマスへも届きうる手数）
const OUT_CAP: u8 = 12;

/// 枠を出た桂が `t` にいるまでに、枠を出てから要る相手の手数の下界。桂は枠の 2五・4五 から7段目へ跳んで出るので、
/// 出た直後は7段目の出口（2一の桂は 1七・3七・5七、8一の桂は 9七・7七・5七）にいる。6段目より上へ戻れるのは成桂だけで、
/// 成桂（金の動き）が段を戻れるのは真後ろへ1段ずつ、筋を変えるのも1手に1筋なので、`(7 − 段) + 出口からの筋の差` 手は要る
fn steps_back(j: usize, t: Coord) -> u8 {
    if t.rank >= 7 {
        return 0;
    }
    let exits: [i8; 3] = if j == 0 { [1, 3, 5] } else { [9, 7, 5] };
    let side = exits.iter().map(|e| (t.file - e).abs()).min().unwrap_or(0);
    ((7 - t.rank) + side) as u8
}

/// 桂の居場所
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Pos {
    /// 枠の中のマス
    At(Coord),
    /// 枠を出た（盤上のどこか。成桂を含む）。数は枠を出てからの相手の手数（`OUT_CAP` で頭打ち）
    Out(u8),
    /// 自分が取った
    Gone,
}

/// (居場所, 枠の歩 [0]・[1] がまだ初期配置にいるか)
type State = (Pos, [bool; 2]);

/// 1枚の桂の状態（[`home_knights`] の結果）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnightState {
    /// 枠の中でいうるマス（正規化座標。段・筋の順）
    pub squares: Vec<Coord>,
    /// 枠を出たかもしれない（盤上のどこかにいうる。成桂を含む）
    pub left: bool,
    /// 自分が取ったかもしれない
    pub captured: bool,
}

impl KnightState {
    /// 今いるマスが `squares` の外かもしれない（枠を出たか、取られたか）
    pub fn maybe_outside(&self) -> bool {
        self.left || self.captured
    }
}

fn dedup(v: &mut Vec<State>) {
    v.sort();
    v.dedup();
}

/// 観測ログを頭から追って、2つの桂の状態を出す。履歴が自駒の配置と食い違ったら None（呼び出し側が上界を書く）
pub fn home_knights(color: Color, log: &ObservationLog) -> Option<[KnightState; 2]> {
    let mut model = GameModel::new(color);
    let mut ks: [Vec<State>; 2] = [0, 1].map(|j| vec![(Pos::At(HOME_SETS[j][0]), [true, true])]);
    // 自分の桂を取られたことがある = 相手が桂を打てたかもしれない
    let mut extra_possible = false;
    let events = log.events();
    let norm = |sq: &str| parse_usi_square(sq).map(|x| normalize(x, color));
    let own = |model: &GameModel| -> HashSet<Coord> {
        model.my_pieces().iter().filter_map(|p| norm(&p.square)).collect()
    };
    let king = |model: &GameModel| -> Option<Coord> {
        model.my_pieces().iter().find(|p| p.role == Role::King).and_then(|p| norm(&p.square))
    };
    let not_attacking = |ks: &mut [Vec<State>; 2], k: Option<Coord>| {
        if let Some(k) = k {
            for st in ks.iter_mut() {
                st.retain(|(p, _)| !matches!(p, Pos::At(s) if attacks_king(*s, k)));
            }
        }
    };
    for (i, event) in events.iter().enumerate() {
        match event {
            Observation::OpponentMoved { captured_my_piece_at, .. } => {
                let occ = own(&model);
                let cap = match captured_my_piece_at.as_deref() {
                    Some(sq) => Some(norm(sq)?),
                    None => None,
                };
                // 駒を取らない手なら自駒のいないマスへ、取る手なら取ったマスへだけ動けた
                let can_enter = |t: Coord| match cap {
                    Some(y) => t == y,
                    None => !occ.contains(&t),
                };
                for (j, st) in ks.iter_mut().enumerate() {
                    // 枠を出た桂は、どの駒が動いたかによらず手数を1つ進める（下界なので、その桂が動かなくても数える）
                    for (p, _) in st.iter_mut() {
                        if let Pos::Out(k) = p {
                            *k = (*k + 1).min(OUT_CAP);
                        }
                    }
                    let mut next = st.clone(); // 別の駒が動いた
                    for &(pos, pawns) in st.iter() {
                        // 枠の歩が前へ出る
                        for k in 0..2 {
                            let p = PAWNS[j][k];
                            if pawns[k] && can_enter(c(p.file, p.rank + 1)) {
                                let mut q = pawns;
                                q[k] = false;
                                next.push((pos, q));
                            }
                        }
                        // 桂が跳ぶ
                        if let Pos::At(s) = pos {
                            for t in knight_targets(s) {
                                let blocked = (0..2).any(|k| pawns[k] && PAWNS[j][k] == t);
                                if blocked || !can_enter(t) {
                                    continue;
                                }
                                let to = if HOME_SETS[j].contains(&t) { Pos::At(t) } else { Pos::Out(0) };
                                next.push((to, pawns));
                            }
                        }
                    }
                    dedup(&mut next);
                    *st = next;
                }
                // 取られた自駒が桂（成桂）なら、以後は相手が打った桂がいうる
                if let Some(y) = cap {
                    let real = normalize(y, color);
                    let lost = model
                        .my_pieces()
                        .iter()
                        .find(|p| parse_usi_square(&p.square) == Some(real))
                        .map(|p| unpromote_role(p.role));
                    if lost == Some(Role::Knight) {
                        extra_possible = true;
                    }
                }
                model.apply(event);
                if !model.consistent() {
                    return None;
                }
                let checked = matches!(events.get(i + 1), Some(Observation::Check { in_check }) if *in_check == color);
                if !checked {
                    not_attacking(&mut ks, king(&model));
                }
            }
            Observation::MyMove { usi, captured, .. } => {
                let (from, to) = match parse_usi(usi)? {
                    ShogiMove::Board { from, to, .. } => (Some(normalize(from, color)), normalize(to, color)),
                    ShogiMove::Drop { to, .. } => (None, normalize(to, color)),
                };
                // 相手の駒がいなかったマス: 飛び駒の通り道（両端を除く）と、駒を取らなかったときの行き先
                let mut empty: Vec<Coord> = Vec::new();
                if let Some(f) = from {
                    let (df, dr) = (to.file - f.file, to.rank - f.rank);
                    if (df == 0 || dr == 0 || df.abs() == dr.abs()) && df.abs().max(dr.abs()) > 1 {
                        let (sf, sr) = (df.signum(), dr.signum());
                        let mut x = c(f.file + sf, f.rank + sr);
                        while x != to {
                            empty.push(x);
                            x = c(x.file + sf, x.rank + sr);
                        }
                    }
                }
                let took = captured.map(unpromote_role);
                if took.is_none() {
                    empty.push(to);
                }
                if took == Some(Role::Knight) {
                    // 枠を出た桂は、出てからの手数で `to` へ届きうるときだけ数える
                    let may_be = |j: usize, p: Pos| match p {
                        Pos::At(s) => s == to,
                        Pos::Out(k) => k >= steps_back(j, to),
                        Pos::Gone => false,
                    };
                    let cand: Vec<usize> = (0..2).filter(|&j| ks[j].iter().any(|&(p, _)| may_be(j, p))).collect();
                    let sure = cand.len() == 1 && !extra_possible;
                    for &j in &cand {
                        let mut next = Vec::new();
                        for &(pos, pawns) in &ks[j] {
                            match pos {
                                _ if sure => next.push((Pos::Gone, pawns)),
                                Pos::At(s) if s == to => next.push((Pos::Gone, pawns)),
                                Pos::Out(_) if may_be(j, pos) => {
                                    next.push((pos, pawns));
                                    next.push((Pos::Gone, pawns));
                                }
                                _ => next.push((pos, pawns)),
                            }
                        }
                        dedup(&mut next);
                        ks[j] = next;
                    }
                } else if took.is_some() {
                    // 桂以外を取った: そのマスに桂はいなかった
                    for st in ks.iter_mut() {
                        st.retain(|(p, _)| *p != Pos::At(to));
                    }
                }
                for (j, st) in ks.iter_mut().enumerate() {
                    // 相手の駒がいなかったマスに桂も歩もいない
                    st.retain(|(p, pawns)| {
                        !matches!(p, Pos::At(s) if empty.contains(s))
                            && (0..2).all(|k| !(pawns[k] && empty.contains(&PAWNS[j][k])))
                    });
                    // 枠の歩のマスで駒を取ったら、その歩はもういない
                    if took.is_some() {
                        for (_, pawns) in st.iter_mut() {
                            for k in 0..2 {
                                if PAWNS[j][k] == to {
                                    pawns[k] = false;
                                }
                            }
                        }
                        dedup(st);
                    }
                }
                model.apply(event);
                if !model.consistent() {
                    return None;
                }
                // 受理された手の後は自玉に王手がかかっていない
                not_attacking(&mut ks, king(&model));
            }
            Observation::MyFoul { .. } | Observation::OpponentFoul { .. } | Observation::Check { .. } => {}
        }
    }
    Some(ks.map(|st| {
        let mut squares: Vec<Coord> =
            st.iter().filter_map(|(p, _)| if let Pos::At(s) = p { Some(*s) } else { None }).collect();
        squares.sort_by_key(|s| (s.rank, s.file));
        squares.dedup();
        KnightState {
            squares,
            left: st.iter().any(|(p, _)| matches!(p, Pos::Out(_))),
            captured: st.iter().any(|(p, _)| *p == Pos::Gone),
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::referee::{Referee, StepResult};

    fn sq(s: &str) -> Coord {
        parse_usi_square(s).unwrap()
    }

    /// 3七玉桂馬狩の形: 出口の 1七・3七・5七が自駒で塞がっているので、2一の桂は枠を出られない。駒を取らない王手の後、
    /// 4六歩が反則なら（4五にはいない）、2五だけが王手できるマス
    #[test]
    fn 桂馬狩の形では2一の桂は枠を出られない() {
        let mut r = Referee::new();
        let moves = [
            "7i7h", "4a3b", "5i4h", "8b7b", "3g3f", "7c7d", "4h3g", "7d7e", "4g4f", "6a5b", "2g2f", "5a6b", "3i3h",
            "9c9d", "3f3e", "9d9e", "3e3d", "3c3d", "6g6f", "2a3c", "4i5h", "3c2e",
        ];
        for m in moves {
            assert_eq!(r.step(m, 0), StepResult::Accepted, "{m}");
        }
        assert!(r.position().in_check(Color::Sente));
        let ks = home_knights(Color::Sente, r.log(Color::Sente)).unwrap();
        assert!(!ks[0].maybe_outside(), "{:?}", ks[0]);
        // 王手中なので玉に利くマスは消さない。2五・4五とも残る
        assert!(ks[0].squares.contains(&sq("2e")) && ks[0].squares.contains(&sq("4e")), "{:?}", ks[0]);
        // 8一の桂も出口（9七・7七・5七）が自駒の歩で塞がっている
        assert!(!ks[1].maybe_outside(), "{:?}", ks[1]);
        // 4六歩の反則は観測としては反則だけなので候補は変わらない（4五にいないと読むのはネットと王手駒の推論の領分）。
        // 受理された 2六歩の取り（2f2e で桂を取る）で、2一の桂が盤から消えたと決まる
        assert_eq!(r.step("4f4e", 0), StepResult::Foul);
        assert_eq!(r.step("2f2e", 0), StepResult::Accepted);
        let ks = home_knights(Color::Sente, r.log(Color::Sente)).unwrap();
        assert!(ks[0].squares.is_empty() && ks[0].captured && !ks[0].left, "{:?}", ks[0]);
    }

    /// 王手の通知だけが欠けたログ: `home_knights` は「王手でなかった」と読んで王手している桂のマスを落とすので、
    /// エンコーダは視界の王手中と突き合わせて上界へ戻す（受理手の手数も自駒も合うので、ほかの欠けの判定では見つからない）
    #[test]
    fn 王手の通知が欠けたログではプレーンは上界へ戻る() {
        use crate::rl::encode::{E_HOME_KNIGHT, NUM_PLANES_V8, check_notice_matches, encode_planes, moves_contiguous};
        let mut r = Referee::new();
        for m in ["3g3f", "1c1d", "5i4h", "2a1c", "4g4f", "9c9d", "4h3g", "1c2e"] {
            assert_eq!(r.step(m, 0), StepResult::Accepted, "{m}");
        }
        let side = Color::Sente;
        let view = r.view(side, [0, 0], 0);
        assert!(view.you_in_check);
        let full = r.log(side);
        // 先手は正規化 = 実座標。プレーン k のマス s の値
        let at = |v: &[f32], k: usize, s: &str| v[(E_HOME_KNIGHT + k) * 81 + crate::rl::action::square_index(sq(s))];
        let outside = |v: &[f32], j: usize| v[(E_HOME_KNIGHT + 2 + j) * 81..(E_HOME_KNIGHT + 3 + j) * 81].to_vec();
        // 欠けていないログ: 2五は候補に残り、枠の中と決まる（出口の 1七・3七は自駒）
        assert!(check_notice_matches(full, side, view.you_in_check));
        let v = encode_planes(NUM_PLANES_V8, &view, full, &HashSet::new());
        assert_eq!(at(&v, 0, "2e"), 1.0);
        assert!(outside(&v, 0).iter().all(|&x| x == 0.0));
        // 最後の王手の通知だけを落とす
        let mut lost = ObservationLog::default();
        for e in full.events() {
            if !matches!(e, Observation::Check { .. }) {
                lost.record(e.clone());
            }
        }
        assert_eq!(lost.events().len() + 1, full.events().len());
        assert!(moves_contiguous(&lost, view.move_number), "受理手は欠けていない");
        assert!(!check_notice_matches(&lost, side, view.you_in_check));
        let ks = home_knights(side, &lost).unwrap();
        assert!(!ks[0].squares.contains(&sq("2e")), "通知が無いと 2五を落とす（だからエンコーダ側で使わない）");
        let v = encode_planes(NUM_PLANES_V8, &view, &lost, &HashSet::new());
        for s in ["2a", "1c", "3c", "2e", "4e"] {
            assert_eq!(at(&v, 0, s), 1.0, "{s}");
        }
        assert!(outside(&v, 0).iter().all(|&x| x == 1.0));
    }

    /// `steps_back` は下界: 駒のない盤で、出口（7段目）に跳んだ桂（成・不成の両方）が6段目より上の各マスへ届く最少の
    /// 相手の手数を幅優先で数え、それと一致する（小さすぎれば絞れず、大きすぎれば取った桂を落とす）
    #[test]
    fn 枠を出た桂が戻る手数の下界は盤上の最短と一致する() {
        use std::collections::{HashMap, VecDeque};
        // 相手の金の動き（正規化座標。前 = 段が増える向き）
        const GOLD: [(i8, i8); 6] = [(0, 1), (-1, 1), (1, 1), (-1, 0), (1, 0), (0, -1)];
        let on_board = |t: Coord| (1..=9).contains(&t.file) && (1..=9).contains(&t.rank);
        for j in 0..2 {
            let exits: [i8; 3] = if j == 0 { [1, 3, 5] } else { [9, 7, 5] };
            // (マス, 成っているか) → 手数
            let mut dist: HashMap<(Coord, bool), u8> = HashMap::new();
            let mut queue = VecDeque::new();
            for f in exits {
                for promoted in [false, true] {
                    dist.insert((c(f, 7), promoted), 0);
                    queue.push_back((c(f, 7), promoted));
                }
            }
            while let Some((s, promoted)) = queue.pop_front() {
                let d = dist[&(s, promoted)];
                let next: Vec<(Coord, bool)> = if promoted {
                    GOLD.iter().map(|(df, dr)| (c(s.file + df, s.rank + dr), true)).collect()
                } else {
                    // 7段目からの跳び先は9段目で、成るしかない
                    knight_targets(s).map(|t| (t, true)).collect()
                };
                for n in next {
                    if on_board(n.0) && !dist.contains_key(&n) {
                        dist.insert(n, d + 1);
                        queue.push_back(n);
                    }
                }
            }
            for rank in 1..=6 {
                for file in 1..=9 {
                    let t = c(file, rank);
                    assert_eq!(steps_back(j, t), dist[&(t, true)], "桂 {j} が {t:?} へ戻る手数");
                    assert!(steps_back(j, t) <= OUT_CAP);
                }
            }
        }
    }

    /// 枠を出てからの手数で絞る: 2一の桂が 3七へ成り込んだ直後に 8五で桂を取ったら、それは 8一の桂と決まる（成桂は
    /// 8五まで5手かかる）。その成桂が 3六・3五・2五と3手で戻ってきたのを取ったら、2一の桂も盤から消えたと決まる
    #[test]
    fn 枠を出た成桂は手数が足りるマスで取ったときだけ候補になる() {
        let mut r = Referee::new();
        let step = |r: &mut Referee, moves: &[&str]| {
            for m in moves {
                assert_eq!(r.step(m, 0), StepResult::Accepted, "{m}");
            }
        };
        step(
            &mut r,
            &[
                "2g2f", "3c3d", "8g8f", "2a3c", "9g9f", "7c7d", "9f9e", "8a7c", "4i5h", "3c4e", "6i6h", "7c8e", "9i9h",
                "4e3g+",
            ],
        );
        let ks = home_knights(Color::Sente, r.log(Color::Sente)).unwrap();
        assert!(ks[0].left && !ks[0].captured, "{:?}", ks[0]);
        // 8五の桂を取る。2一の桂は枠を出たかもしれないが、出てから 0 手なので 8五にはいない
        step(&mut r, &["8f8e"]);
        let ks = home_knights(Color::Sente, r.log(Color::Sente)).unwrap();
        assert!(ks[1].squares.is_empty() && ks[1].captured && !ks[1].left, "{:?}", ks[1]);
        assert!(ks[0].left && !ks[0].captured, "{:?}", ks[0]);
        // 成桂が 3六 → 3五 → 2五 と戻り（出てから3手）、2六の歩で取る
        step(&mut r, &["3g3f", "9h9g", "3f3e", "9g9f", "3e2e", "2f2e"]);
        let ks = home_knights(Color::Sente, r.log(Color::Sente)).unwrap();
        assert!(ks[0].squares.is_empty() && ks[0].captured && !ks[0].left, "{:?}", ks[0]);
        assert!(ks[1].squares.is_empty() && ks[1].captured && !ks[1].left, "{:?}", ks[1]);
    }

    /// 健全性: 自己対局で、真の初期配置の桂（取られていなければ）は、`squares` にいるか `maybe_outside` が立っている。
    /// 自分が取った（盤から消えた）なら `captured` が立っている
    #[test]
    fn 自己対局で真の桂を落とさない() {
        use rand::{Rng, SeedableRng, rngs::StdRng};
        let mut rng = StdRng::seed_from_u64(20261130);
        let mut checked = 0u64;
        let mut tight = 0u64;
        for _game in 0..40 {
            let mut r = Referee::new();
            // 真の桂の追跡（実マス）。None = 盤から消えた（取られた）
            let mut truth: [[Option<Coord>; 2]; 2] = [
                [Some(sq("2a")), Some(sq("8a"))], // 先手から見た相手 = 後手の桂（正規化 2一・8一 = 実 2a・8a）
                [Some(sq("8i")), Some(sq("2i"))], // 後手から見た相手 = 先手の桂（正規化 2一 = 実 8i）
            ];
            for _ply in 0..200 {
                if r.ended().is_some() {
                    break;
                }
                let side = r.to_move();
                let legal = r.position().legal_moves();
                if legal.is_empty() {
                    break;
                }
                // ときどき反則も混ぜる（候補手から1つ試す）
                if rng.random::<f64>() < 0.2 {
                    let view = r.view(side, [0, 0], 0);
                    let cands = crate::rl::action::candidate_usis(&view);
                    if !cands.is_empty() {
                        let u = &cands[rng.random_range(0..cands.len())];
                        if !r.is_legal(u) {
                            if let StepResult::Ended { .. } = r.step(u, 0) {
                                break;
                            }
                            continue;
                        }
                    }
                }
                let mv = legal[rng.random_range(0..legal.len())].clone();
                let usi = mv.to_usi();
                if let Some(ShogiMove::Board { from, to, .. }) = parse_usi(&usi) {
                    // side の駒が from → to。相手の桂（side が持ち主）の追跡を進め、to で取られた桂を消す
                    let owner_view = if side == Color::Sente { 1 } else { 0 }; // side の桂を追っているのは相手側の視点
                    let victim_view = if side == Color::Sente { 0 } else { 1 };
                    for k in truth[owner_view].iter_mut() {
                        if *k == Some(from) {
                            *k = Some(to);
                        }
                    }
                    for k in truth[victim_view].iter_mut() {
                        if *k == Some(to) {
                            *k = None;
                        }
                    }
                }
                if let StepResult::Ended { .. } = r.step(&usi, 0) {
                    break;
                }
                for (vi, color) in [Color::Sente, Color::Gote].into_iter().enumerate() {
                    let ks = home_knights(color, r.log(color)).expect("審判のログは自駒と食い違わない");
                    for j in 0..2 {
                        checked += 1;
                        match truth[vi][j] {
                            Some(real) => {
                                let at = normalize(real, color);
                                assert!(
                                    ks[j].squares.contains(&at) || ks[j].left,
                                    "{color:?} の桂 {j} が {at:?} にいるのに {:?}",
                                    ks[j]
                                );
                                if !ks[j].maybe_outside() {
                                    tight += 1;
                                }
                            }
                            None => assert!(ks[j].captured, "{color:?} の桂 {j} は取ったのに {:?}", ks[j]),
                        }
                    }
                }
            }
        }
        assert!(checked > 2_000 && tight > 0, "{checked} {tight}");
    }
}
