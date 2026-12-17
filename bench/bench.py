#!/usr/bin/env python3
"""Runs testbed tasks through the agent and scores them from the testbed's state file.

Usage: python3 bench.py [--runs 3] [--only T01,T04] [--agent PATH] [--native]
Tasks with needs_confirmation are answered automatically: T08 'y', T10 'n'.
Results are appended to results.jsonl next to this file.
"""
import argparse, json, os, signal, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
STATE = os.path.expanduser("~/.local/share/argus/testbed_state.json")
ANSWERS = {"T08": "y\n", "T10": "n\n"}


def start_testbed(native):
    env = dict(os.environ)
    if not native:
        env["GDK_BACKEND"] = "x11"
    p = subprocess.Popen([sys.executable, os.path.join(ROOT, "testbed", "testbed.py")], env=env,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(2.5)
    return p


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=1)
    ap.add_argument("--only", default="")
    ap.add_argument("--agent", default=os.path.join(ROOT, "agent", "target", "release", "argus"))
    ap.add_argument("--native", action="store_true", help="run testbed as a native Wayland app (needs bridge)")
    a = ap.parse_args()
    tasks = json.load(open(os.path.join(HERE, "testbed_tasks.json"), encoding="utf-8"))
    if a.only:
        keep = set(a.only.split(","))
        tasks = [t for t in tasks if t["id"] in keep]
    out = open(os.path.join(HERE, "results.jsonl"), "a", encoding="utf-8")
    passed = total = 0
    for t in tasks:
        for run in range(1, a.runs + 1):
            tb = start_testbed(a.native)
            t0 = time.time()
            try:
                r = subprocess.run([a.agent, "run", t["task"]], input=ANSWERS.get(t["id"], "n\n"),
                                   capture_output=True, text=True, timeout=300)
                log = r.stdout + r.stderr
            except subprocess.TimeoutExpired:
                log = "TIMEOUT"
            secs = time.time() - t0
            time.sleep(1.0)
            state = json.load(open(STATE, encoding="utf-8"))
            ok = bool(eval(t["check"], {}, {"state": state}))
            tb.send_signal(signal.SIGTERM)
            tb.wait(timeout=5)
            cost = next((l for l in log.splitlines() if l.startswith("— ") and "tokens" in l), "")
            total += 1
            passed += ok
            print(f"{t['id']} run{run}: {'PASS' if ok else 'FAIL'}  {secs:5.1f}s  {cost}")
            out.write(json.dumps({"id": t["id"], "run": run, "ok": ok, "secs": round(secs, 1), "cost_line": cost,
                                  "time": time.strftime("%Y-%m-%d %H:%M"), "tail": log[-600:]}, ensure_ascii=False) + "\n")
    print(f"\n{passed}/{total} passed ({100 * passed / max(total, 1):.0f}%)")


if __name__ == "__main__":
    main()
