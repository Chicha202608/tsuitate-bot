//! **定跡のラインごとの勝率**（2026-12-01）。定跡ファイルの各ラインについて、そのラインを指す側
//! （ライン側）と相手を `--games` 局（先後交代）対局させ、ライン側から見た成績を 1行=1ライン の JSONL で出す。
//! 学習の定跡（`rl_openings_v2.json` など）から勝率の低いラインを弾く材料
//! （弾くのは `scripts/openings/filter_by_winrate.py`）。
//!
//!     cargo run --release --bin line_eval -- --book rl_openings_v2.json --games 40 \
//!         [--net rl_policy:models/rl_scratch7w_v3.bin] [--opp rl_scratch7w_v3] \
//!         [--lines 37..591 | --lines 3,17,250] [--shard 0/8] [--seed 20261201] > lines.jsonl
//!
//! - ライン側は `--net` を `ForcedOpening`（学習・arena の強制と同じ止め方 = 接触・王手・自分の反則・
//!   ラインの終わり）で包み、ライン L を毎局指させる（後手は点対称に読む）。以後は `--net` が指す
//! - 相手は `--opp` そのもの。既定の `rl_scratch7w_v3` は内蔵の定跡（第1版の 37本）から毎局1本引く。
//!   なので、ライン側と相手が同じネットなら「第1版の定跡の平均」に対して 50% が基準になる
//! - 1ラインの局は `selfplay::run_match_with_seeds` で並列に回す（局の seed はラインの添字と `--seed` から）。
//!   同じ引数なら同じ結果（方策ネット同士は壁時計の打ち切りを持たない）
//! - `--shard i/n` はライン（`--lines` で絞った後）を n 個に分けた i 番目だけを回す（CI の matrix 用）

use tsuitate_bot::rl::forced::{ForcedOpening, ForcedSides, book_from_json};
use tsuitate_bot::selfplay::{mix, run_match_with_seeds};
use tsuitate_bot::strategy::{self, Strategy};

struct Args {
    book: String,
    games: u32,
    net: String,
    opp: String,
    /// 測るラインの添字（None なら全部）
    lines: Option<Vec<usize>>,
    shard: (usize, usize),
    seed: u64,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        book: "rl_openings_v2.json".into(),
        games: 40,
        net: "rl_policy:models/rl_scratch7w_v3.bin".into(),
        opp: "rl_scratch7w_v3".into(),
        lines: None,
        shard: (0, 1),
        seed: 20_261_201,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut v = || it.next().ok_or_else(|| format!("{k} に値が無い"));
        match k.as_str() {
            "--book" => a.book = v()?,
            "--games" => a.games = v()?.parse().map_err(|_| "--games は整数")?,
            "--net" => a.net = v()?,
            "--opp" => a.opp = v()?,
            "--seed" => a.seed = v()?.parse().map_err(|_| "--seed は整数")?,
            "--lines" => {
                let s = v()?;
                a.lines = Some(match s.split_once("..") {
                    Some((lo, hi)) => {
                        let lo: usize = lo.parse().map_err(|_| "--lines の lo")?;
                        let hi: usize = hi.parse().map_err(|_| "--lines の hi")?;
                        (lo..hi).collect()
                    }
                    None => s
                        .split(',')
                        .map(|x| x.trim().parse::<usize>().map_err(|_| format!("--lines の添字: {x}")))
                        .collect::<Result<_, _>>()?,
                });
            }
            "--shard" => {
                let s = v()?;
                let (i, n) = s.split_once('/').ok_or("--shard は i/n")?;
                let (i, n): (usize, usize) = (i.parse().map_err(|_| "--shard の i")?, n.parse().map_err(|_| "--shard の n")?);
                if n == 0 || i >= n {
                    return Err(format!("--shard {s}: 0 ≤ i < n"));
                }
                a.shard = (i, n);
            }
            _ => return Err(format!("知らない引数: {k}")),
        }
    }
    if a.games == 0 || a.games % 2 != 0 {
        return Err("--games は正の偶数（先後を同数にする）".into());
    }
    Ok(a)
}

fn main() {
    let args = parse_args().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let json = std::fs::read_to_string(&args.book).unwrap_or_else(|e| {
        eprintln!("{}: {e}", args.book);
        std::process::exit(2);
    });
    let meta: serde_json::Value = serde_json::from_str(&json).expect("定跡ファイルが JSON でない");
    let entries = meta["lines"].as_array().expect("定跡ファイルに lines が無い");
    let book = book_from_json(&json, 1.0, None, ForcedSides::Both).unwrap_or_else(|e| {
        eprintln!("{}: {e}", args.book);
        std::process::exit(2);
    });
    let lengths = book.line_lengths();
    for name in [&args.net, &args.opp] {
        if strategy::make(name).is_none() {
            eprintln!("戦略が作れない: {name}");
            std::process::exit(2);
        }
    }
    let all: Vec<usize> = match &args.lines {
        Some(v) => {
            if let Some(&bad) = v.iter().find(|&&i| i >= lengths.len()) {
                eprintln!("--lines の添字 {bad} がラインの数 {} を超える", lengths.len());
                std::process::exit(2);
            }
            v.clone()
        }
        None => (0..lengths.len()).collect(),
    };
    let ids: Vec<usize> = all.iter().enumerate().filter(|(k, _)| k % args.shard.1 == args.shard.0).map(|(_, &i)| i).collect();
    eprintln!(
        "line_eval: {} の {} 本（指定 {} 本の shard {}/{}）× {} 局、ライン側 {} / 相手 {}",
        args.book,
        ids.len(),
        all.len(),
        args.shard.0,
        args.shard.1,
        args.games,
        args.net,
        args.opp
    );
    for id in ids {
        let started = std::time::Instant::now();
        let plan = book.fixed_plan(id).expect("範囲内のライン");
        let net = args.net.as_str();
        let make_a = |s: tsuitate_bot::selfplay::GameSeeds| -> Box<dyn Strategy> {
            let inner: Box<dyn Strategy> = strategy::make_seeded(net, s.seed).expect("検査済みの戦略名");
            Box::new(ForcedOpening::new(inner, plan.clone()))
        };
        let opp = args.opp.as_str();
        let make_b = |s: tsuitate_bot::selfplay::GameSeeds| -> Box<dyn Strategy> {
            strategy::make_seeded(opp, s.seed).expect("検査済みの戦略名")
        };
        let stats = run_match_with_seeds(args.games, mix(args.seed ^ mix(id as u64)), &make_a, &make_b);
        // 先後別（ライン側が先手 = game_no が偶数）
        let mut by_color = [[0u32; 3]; 2];
        let mut plies = 0u64;
        for g in &stats.per_game {
            let c = if g.a_is_sente { 0 } else { 1 };
            let k = if g.score_a > 0.5 { 0 } else if g.score_a < 0.5 { 1 } else { 2 };
            by_color[c][k] += 1;
            plies += u64::from(g.plies);
        }
        let e = &entries[id];
        let row = serde_json::json!({
            "line": id,
            "name": e["name"],
            "category": e["category"],
            "forced_len": lengths[id],
            "games": stats.games,
            "wins": stats.wins_a,
            "losses": stats.wins_b,
            "draws": stats.draws,
            "score": stats.score_rate(),
            "sente": by_color[0],
            "gote": by_color[1],
            "avg_plies": plies as f64 / f64::from(stats.games.max(1)),
            "net": args.net,
            "opp": args.opp,
            "seed": args.seed,
            "book": args.book,
        });
        println!("{row}");
        eprintln!(
            "  #{id} {}: {}-{}-{} score {:.3}（{:.1}s）",
            e["name"].as_str().unwrap_or("?"),
            stats.wins_a,
            stats.wins_b,
            stats.draws,
            stats.score_rate(),
            started.elapsed().as_secs_f64()
        );
    }
}
