"""定跡ファイルから、ライン側の成績が低いラインを弾く（`bin/line_eval` の結果を使う）。

    python3 -I scripts/openings/filter_by_winrate.py <rl_openings_v2.json> <line_eval の結果.jsonl...> \
        --threshold 0.35 [--keep-first 37] [--min-games 40] [--rule point|upper] --out <出力.json> [--report <表.md>]

- 成績は `score`（ライン側の勝ち 1・引き分け 0.5 の平均）
- `--rule point`（既定）: 点推定が `--threshold` 未満なら弾く
- `--rule upper`: 95% 信頼区間の上端（Wilson）でも `--threshold` 未満なら弾く（＝有意に低いものだけ弾く。慎重な側）
- 先頭の `--keep-first` 本（既定 37 = 第1版と同じ部分）は弾かない（第1版と同じ添字で同じラインを指す約束を守る）。
  結果が無い・局数が `--min-games` に足りないラインも弾かない（測れていないものは残す）
- 残すラインの文字は元のファイルのまま写す（`build_v2.py` と同じく、既存の部分の添字と中身を変えない）。
  弾いたラインより後ろの添字は詰まる
- 同じラインの結果が複数あれば（下位だけ別の `--seed` で測り直したとき）局を足し合わせる
"""
import argparse
import json
import math
import re
import sys


def wilson_upper(score, n, z=1.96):
    if n == 0:
        return 1.0
    p = score
    d = 1 + z * z / n
    c = p + z * z / (2 * n)
    r = z * math.sqrt(p * (1 - p) / n + z * z / (4 * n * n))
    return (c + r) / d


def split_entries(src):
    """lines の配列の中身を、ライン1本ずつの元の文字に分ける（4字下げの `{` 〜 `}`）"""
    start = src.index('"lines": [') + len('"lines": [')
    end = src.index("\n  ],\n", start)
    body = src[start:end]
    parts = re.split(r"(?<=\n    \}),(?=\n    \{)", body)
    return src[:start], parts, src[end:]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("book")
    ap.add_argument("results", nargs="+")
    ap.add_argument("--threshold", type=float, required=True)
    ap.add_argument("--keep-first", type=int, default=37)
    ap.add_argument("--min-games", type=int, default=1)
    ap.add_argument("--rule", choices=["point", "upper"], default="point")
    ap.add_argument("--out", required=True)
    ap.add_argument("--report")
    a = ap.parse_args()

    src = open(a.book, encoding="utf-8").read()
    doc = json.loads(src)
    lines = doc["lines"]
    head, parts, tail = split_entries(src)
    assert len(parts) == len(lines), (len(parts), len(lines))
    for p, l in zip(parts, lines):
        assert json.loads(p) == l, "ラインの切り出しが中身と合わない"

    res = {}
    for path in a.results:
        for row in open(path, encoding="utf-8"):
            row = row.strip()
            if not row:
                continue
            r = json.loads(row)
            i = r["line"]
            if r["name"] != lines[i].get("name"):
                sys.exit(f"ライン {i} の名前が定跡ファイルと違う: {r['name']} / {lines[i].get('name')}（別の版の結果？）")
            if i in res:
                # 測り直し（別の seed）は局を足し合わせる。同じ seed は同じ局なので二重に数えない
                prev = res[i]
                if r.get("seed") in prev["seeds"]:
                    sys.exit(f"ライン {i} の同じ seed {r.get('seed')} の結果が2つある（{path}）")
                for k in ("games", "wins", "losses", "draws"):
                    prev[k] += r[k]
                prev["score"] = (prev["wins"] + 0.5 * prev["draws"]) / prev["games"]
                prev["seeds"].append(r.get("seed"))
            else:
                res[i] = dict(r, seeds=[r.get("seed")])

    drop = []
    rows = []
    for i, l in enumerate(lines):
        r = res.get(i)
        if r is None:
            rows.append((i, l, None, None, "未計測"))
            continue
        n = r["games"]
        s = r["score"]
        up = wilson_upper(s, n)
        low = s < a.threshold if a.rule == "point" else up < a.threshold
        if i < a.keep_first:
            verdict = "残す（第1版）" if low else "残す"
        elif n < a.min_games:  # 足し合わせた局数で見る
            verdict = "残す（局数不足）"
        elif low:
            verdict = "弾く"
            drop.append(i)
        else:
            verdict = "残す"
        rows.append((i, l, r, up, verdict))

    kept = [p for i, p in enumerate(parts) if i not in set(drop)]
    out = head + ",".join(kept) + tail
    new = json.loads(out)
    assert new["lines"][: a.keep_first] == lines[: a.keep_first]
    assert len(new["lines"]) == len(lines) - len(drop)
    open(a.out, "w", encoding="utf-8").write(out)
    print(f"{len(lines)} 本 → {len(new['lines'])} 本（弾いた {len(drop)} 本、計測済み {len(res)} 本）", file=sys.stderr)

    if a.report:
        with open(a.report, "w", encoding="utf-8") as f:
            f.write(f"閾値 {a.threshold}（{a.rule}）・先頭 {a.keep_first} 本は弾かない。成績はライン側の score（引き分け 0.5）\n\n")
            f.write("| # | ライン | 系統 | 局 | 勝-負-分 | score | 上端 | 判定 |\n|---|---|---|---|---|---|---|---|\n")
            for i, l, r, up, v in sorted(rows, key=lambda x: (x[2] is None, x[2]["score"] if x[2] else 0)):
                if r is None:
                    f.write(f"| {i} | {l.get('name')} | {l.get('category')} | – | – | – | – | {v} |\n")
                else:
                    f.write(
                        f"| {i} | {l.get('name')} | {l.get('category')} | {r['games']} | {r['wins']}-{r['losses']}-{r['draws']} "
                        f"| {r['score']:.3f} | {up:.3f} | {v} |\n"
                    )


if __name__ == "__main__":
    main()
