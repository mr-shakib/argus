#!/usr/bin/env python3
"""Replay recorded agent steps against any OpenAI-compatible model and score its choices.

Each step in ~/.local/share/argus/runs/*/steps.jsonl holds the prompt the agent sent and the
decision it acted on. Replaying only text-only steps (no screenshot) from successful runs gives
a cheap offline check of whether another model would pick the same next action.

  python3 bench/replay.py --model qwen3.5:4b --base-url http://localhost:11434/v1 --limit 45
  python3 bench/replay.py --model qwen3.5:4b --think          # let the model reason first (slow)
"""
import argparse, glob, json, os, re, time, urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
RUNS = os.path.expanduser("~/.local/share/argus/runs")


def system_prompt():
    src = open(os.path.join(ROOT, "agent", "src", "agent.rs"), encoding="utf-8").read()
    return re.search(r'const SYSTEM: &str = r#"(.*?)"#;', src, re.S).group(1)


def normalise(d):
    """Same leniency as the agent: "click {43}" / "click 43" → action click, element 43."""
    if not isinstance(d, dict):
        return None
    act = str(d.get("action", "")).strip()
    m = re.match(r"^([a-z_]+)\s*[\({\[]?\s*(.*?)\s*[\)}\]]?$", act, re.S)
    if m:
        act, arg = m.group(1), m.group(2).strip().strip('"\'')
        if arg:
            field = {"type": "text", "key": "keys", "open_app": "app", "save_as": "path"}.get(act, "element")
            if d.get(field) in (None, ""):
                d[field] = arg
    d["action"] = act
    try:
        d["element"] = int(d["element"]) if d.get("element") not in (None, "") else None
    except (TypeError, ValueError):
        d["element"] = None
    return d


def same(a, b):
    """Does decision b do what a did? (a = recorded, successful)"""
    if a["action"] != b["action"]:
        # Acceptable equivalents.
        pair = {a["action"], b["action"]}
        if pair == {"click", "double_click"} and a.get("element") == b.get("element"):
            return True
        return False
    act = a["action"]
    if act in ("click", "double_click", "right_click"):
        return a.get("element") is not None and a.get("element") == b.get("element")
    if act == "type":
        ta, tb = (a.get("text") or "").strip().lower(), (b.get("text") or "").strip().lower()
        return ta == tb or ta.replace(" ", "") == tb.replace(" ", "")
    if act == "key":
        return (a.get("keys") or "").lower().replace(" ", "") == (b.get("keys") or "").lower().replace(" ", "")
    if act == "open_app":
        if not a.get("app"):
            return True  # older logs did not record the app
        return (a.get("app") or "").lower() in (b.get("app") or b.get("text") or "").lower() or \
               (b.get("app") or "").lower() in (a.get("app") or "").lower()
    if act == "save_as":
        if not a.get("path"):
            return True  # older logs did not record the path
        return os.path.expanduser(a.get("path") or "") == os.path.expanduser(b.get("path") or b.get("text") or "")
    return True  # done, look, wait, focus_window…


def steps(limit):
    out = []
    files = sorted(glob.glob(f"{RUNS}/*/steps.jsonl"), key=os.path.getmtime, reverse=True)
    for f in files:
        rows = [json.loads(l) for l in open(f, encoding="utf-8")]
        if not rows or rows[-1]["decision"]["action"] != "done":
            continue  # only runs that finished
        for r in rows:
            if r.get("image") is False and r["decision"]["action"] not in ("look",):
                out.append(r)
        if len(out) >= limit:
            break
    return out[:limit]


def call(base, model, key, system, prompt, think):
    body = {"model": model, "temperature": 0, "response_format": {"type": "json_object"},
            "messages": [{"role": "system", "content": system}, {"role": "user", "content": prompt}]}
    if not think:
        body["reasoning_effort"] = "none"
    req = urllib.request.Request(base.rstrip("/") + "/chat/completions", data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json", "Authorization": f"Bearer {key or 'none'}"})
    t = time.time()
    r = json.load(urllib.request.urlopen(req, timeout=600))
    msg = r["choices"][0]["message"]
    text = msg.get("content") or ""
    try:
        d = json.JSONDecoder().raw_decode(text[text.index("{"):])[0]
    except Exception:
        d = None
    return normalise(d), time.time() - t, r.get("usage", {})


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--base-url", default="http://localhost:11434/v1")
    ap.add_argument("--key", default=os.environ.get("REPLAY_API_KEY", ""))
    ap.add_argument("--limit", type=int, default=45)
    ap.add_argument("--think", action="store_true")
    a = ap.parse_args()
    system = system_prompt()
    rows = steps(a.limit)
    ok = valid = 0
    times = []
    by_action = {}
    os.makedirs(os.path.join(HERE, "replay-out"), exist_ok=True)
    log = open(os.path.join(HERE, "replay-out", f"{a.model.replace(':', '_').replace('/', '_')}{'-think' if a.think else ''}.jsonl"), "w")
    for i, r in enumerate(rows, 1):
        ref = normalise(dict(r["decision"]))
        d, secs, _ = call(a.base_url, a.model, a.key, system, r["prompt"], a.think)
        times.append(secs)
        log.write(json.dumps({"want": ref, "got": d, "secs": secs}, ensure_ascii=False) + "\n")
        hit = d is not None and same(ref, d)
        valid += d is not None
        ok += hit
        s = by_action.setdefault(ref["action"], [0, 0]); s[0] += hit; s[1] += 1
        got = "INVALID" if d is None else f'{d["action"]} {d.get("element") or ""} {(d.get("text") or d.get("keys") or d.get("app") or d.get("path") or "")[:30]}'
        want = f'{ref["action"]} {ref.get("element") or ""} {(ref.get("text") or ref.get("keys") or ref.get("app") or ref.get("path") or "")[:30]}'
        print(f"{i:3} {'✓' if hit else '✗'} {secs:5.1f}s  want: {want:45} got: {got}", flush=True)
    n = len(rows)
    times.sort()
    print(f"\n{a.model}{' (thinking)' if a.think else ''}: {ok}/{n} same action ({100*ok/n:.0f}%), "
          f"{valid}/{n} valid JSON, median {times[n//2]:.1f}s/step")
    print("by action: " + ", ".join(f"{k} {v[0]}/{v[1]}" for k, v in sorted(by_action.items())))


if __name__ == "__main__":
    main()
