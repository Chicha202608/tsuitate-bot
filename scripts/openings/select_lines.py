"""抽出した序盤（extract_openings.py の出力）から、定跡に足すライン案を選ぶ。

- 節 = (手数 k, k 手後の自駒の配置)。手順前後は同じ節になる
- 候補 = MIN_SUPPORT 局以上が通り、MIN_SUPPORT 局以上が通る続きを持たない節（= 裏付けのある最長の形）で、
  MIN_LEN 手以上のもの。代表の手順は、その節を通った対局で最も多い手順
- 既にある定跡のラインの途中までと同じ配置（＝既存のラインを短く切っただけ）の候補は外す
- 対局 g が候補 L に「乗る」= 短いほうの手数 k（3 以上）で配置が同じ（g は L の途中で接触して切れたか、L まで進んだ）
- まだ乗っていない対局を最も多く拾う候補から順に N 本選ぶ（同数なら裏付けの多いほう・長いほう）

使い方: python3 -I select_lines.py <rows.json> <rl_openings.json> <出力.json> <出力.md> [N=100]
"""
import collections
import json
import sys

MIN_SUPPORT = 2
MIN_LEN = 3
SINGLE_MIN_LEN = 5

sys.path.insert(0, sys.argv[0].rsplit("/", 1)[0])
from extract_openings import cut_book, formations  # noqa: E402


def features(line):
    """系統と名前のための特徴（最終の自駒の配置から）。"""
    own = dict(formations(line)[-1])
    pos = {}
    for sq, p in own.items():
        pos.setdefault(p, []).append(sq)
    rook = (pos.get("r") or pos.get("+r") or ["?"])[0]
    bishop = (pos.get("b") or pos.get("+b") or ["?"])[0]
    king = pos["k"][0]
    pawns = set(pos.get("p", []))
    return rook, bishop, king, pawns


KANJI = "〇一二三四五六七八九"


def jp(sq):
    return f"{sq[0]}{KANJI['abcdefghi'.index(sq[1]) + 1]}"


def classify(line):
    rook, bishop, king, pawns = features(line)
    rf = rook[0]
    advanced = {f for f in "123456789" if any(f"{f}{r}" in pawns for r in "ed")}
    if rf == "2":
        if "2" in advanced:
            cat = "居飛車速攻"
        elif "1" in advanced:
            cat = "端攻め"
        elif "9" in advanced:
            cat = "左端攻め"
        elif rook != "2h":
            cat = "浮き飛車"
        elif advanced:
            cat = "居飛車 歩突き"
        else:
            cat = "囲うだけ"
    else:
        cat = {"1": "端攻め", "3": "三間飛車", "4": "四間飛車", "5": "中飛車", "6": "六間飛車",
               "7": "七間飛車", "8": "向い飛車", "9": "九間飛車"}.get(rf, "その他")
    if cat in ("囲うだけ", "居飛車 歩突き") and bishop == "7g":
        cat = "居飛車 7七角"
    own = dict(formations(line)[-1])
    home = {"l": {"1i", "9i"}, "n": {"2i", "8i"}, "s": {"3i", "7i"}, "g": {"4i", "6i"}}
    kanji = {"l": "香", "n": "桂", "s": "銀", "g": "金"}
    parts = []
    if rook != "2h":
        parts.append(f"{jp(rook)}飛")
    if bishop != "8h":
        parts.append(f"{jp(bishop)}角")
    if king != "5i":
        parts.append(f"{jp(king)}玉")
    for p in "sgnl":
        for sq in sorted(sq for sq, q in own.items() if q == p and sq not in home[p]):
            parts.append(f"{jp(sq)}{kanji[p]}")
    moved_pawns = sorted((sq for sq in pawns if sq[1] != "g"), reverse=True)
    if moved_pawns:
        parts.append("歩" + "・".join(jp(sq) for sq in moved_pawns))
    return cat, " ".join(parts)


def main():
    rows = json.load(open(sys.argv[1], encoding="utf-8"))
    book = json.load(open(sys.argv[2], encoding="utf-8"))["lines"]
    n_want = int(sys.argv[5]) if len(sys.argv) > 5 else 100

    book_nodes = set()
    for bl in book:
        for k, f in enumerate(formations(cut_book(bl["moves"])), 1):
            book_nodes.add((k, f))

    games = []
    for r in rows:
        forms = formations(r["line"])
        games.append((r, forms))

    through = collections.defaultdict(list)  # 節 → 通った対局の添字
    for gi, (r, forms) in enumerate(games):
        for k, f in enumerate(forms, 1):
            through[(k, f)].append(gi)
    children = collections.defaultdict(set)
    for gi, (r, forms) in enumerate(games):
        for k in range(1, len(forms)):
            children[(k, forms[k - 1])].add((k + 1, forms[k]))

    cands = []
    for node, gis in through.items():
        k, f = node
        if len(gis) < MIN_SUPPORT or k < MIN_LEN:
            continue
        if any(len(through[c]) >= MIN_SUPPORT for c in children[node]):
            continue
        if node in book_nodes:
            continue
        rep = collections.Counter(tuple(games[gi][0]["line"][:k]) for gi in gis).most_common(1)[0][0]
        cands.append({"node": node, "line": list(rep), "forms": formations(list(rep)), "support": len(gis)})

    def rides(gi, c):
        forms = games[gi][1]
        k = min(len(forms), len(c["forms"]))
        return k >= 3 and forms[k - 1] == c["forms"][k - 1]

    eligible = [gi for gi, (r, forms) in enumerate(games) if len(forms) >= 3]
    for c in cands:
        c["riders"] = {gi for gi in eligible if rides(gi, c)}
    print(f"games: {len(games)} (3手以上 {len(eligible)}), candidates: {len(cands)}")

    chosen, covered = [], set()
    pool = list(cands)
    while pool and len(chosen) < n_want:
        best = max(pool, key=lambda c: (len(c["riders"] - covered), c["support"], len(c["line"])))
        pool.remove(best)
        best["new"] = len(best["riders"] - covered)
        covered |= best["riders"]
        chosen.append(best)
    print(f"chosen: {len(chosen)}, games riding some chosen line: {len(covered)} / {len(eligible)}")

    # 1局だけが指した形（その対局の序盤の最後の配置を、ほかの対局が通っていない）も足す。SINGLE_MIN_LEN 手以上
    n_supported = len(chosen)
    for gi, (r, forms) in enumerate(games):
        k = len(forms)
        if k < SINGLE_MIN_LEN or len(through[(k, forms[-1])]) != 1 or (k, forms[-1]) in book_nodes:
            continue
        c = {"node": (k, forms[-1]), "line": list(r["line"]), "forms": forms, "support": 1}
        c["riders"] = {g for g in eligible if rides(g, c)}
        c["new"] = len(c["riders"] - covered)
        chosen.append(c)
    for c in chosen:
        covered |= c["riders"]
    print(f"single-game lines: {len(chosen) - n_supported}, total {len(chosen)}, riding: {len(covered)} / {len(eligible)}")

    # 重み: 各対局の1票を、乗っているラインに等分して配る → その平方根 → 平均 1 に正規化
    mass = collections.Counter()
    share = collections.Counter()
    for c in chosen:
        for g in c["riders"]:
            share[g] += 1
    for i, c in enumerate(chosen):
        mass[i] = sum(1.0 / share[g] for g in c["riders"])
    root = [mass[i] ** 0.5 for i in range(len(chosen))]
    mean = sum(root) / len(root)
    for i, c in enumerate(chosen):
        c["mass"] = mass[i]
        c["weight"] = max(0.05, round(root[i] / mean, 2))
    ws = sorted(c["weight"] for c in chosen)
    print("weight min/median/max:", ws[0], ws[len(ws) // 2], ws[-1], "sum", round(sum(ws), 1))

    out_lines, md = [], []
    md.append("| # | 系統 | 名前 | 手数 | 到達 | 乗る局 | 匿名/名前つき/bot | 相手の勝率 | 手順 |")
    md.append("| --- | --- | --- | --- | --- | --- | --- | --- | --- |")
    seen_names = collections.Counter()
    cat_count = collections.Counter()
    for i, c in enumerate(chosen):
        cat, name = classify(c["line"])
        seen_names[(cat, name)] += 1
        if seen_names[(cat, name)] > 1:
            name = f"{name} ({seen_names[(cat, name)]})"
        cat_count[cat] += 1
        rs = [games[gi][0] for gi in c["riders"]]
        kinds = collections.Counter(r["kind"] for r in rs)
        wins = sum(r["opp_won"] for r in rs)
        out_lines.append({"name": f"実戦 {name}", "moves": c["line"], "category": cat, "features": [],
                          "weight": c["weight"]})
        md.append(
            f"| {i + 1} | {cat} | {name} | {len(c['line'])} | {c['support']} | {len(rs)} (重み {c['weight']}) | "
            f"{kinds['anon']}/{kinds['named']}/{kinds['bot']} | {100 * wins / len(rs):.0f}% | {' '.join(c['line'])} |"
        )
    json.dump({"lines": out_lines}, open(sys.argv[3], "w", encoding="utf-8"), ensure_ascii=False, indent=2)
    open(sys.argv[4], "w", encoding="utf-8").write("\n".join(md) + "\n")
    print("categories:", dict(cat_count.most_common()))
    lens = sorted(len(c["line"]) for c in chosen)
    print("len min/median/max:", lens[0], lens[len(lens) // 2], lens[-1])
    print("support>=3:", sum(c["support"] >= 3 for c in chosen), "new>=1:", sum(c["new"] >= 1 for c in chosen))


if __name__ == "__main__":
    main()
