#!/usr/bin/env python3
"""Real-app tasks. Works only inside ~/argus-bench; restores any setting it changes.

Usage: python3 bench/real.py [--only R1,R4] [--runs 1]
Windows the agent opened are closed afterwards, but only after the bridge confirms the
focused window is the expected one (never sends a close key to anything else).
"""
import argparse, json, os, shutil, subprocess, time, zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
AGENT = os.path.expanduser("~/.local/bin/argus")
B = os.path.expanduser("~/argus-bench")
DBUS = ["gdbus", "call", "--session", "--dest", "com.bitstreamhq.Argus", "--object-path", "/com/bitstreamhq/Argus", "--method"]


def wins():
    out = subprocess.run(DBUS + ["com.bitstreamhq.Argus.ListWindows"], capture_output=True, text=True).stdout
    raw = out.strip()[2:-3].encode().decode("unicode_escape").encode("latin-1").decode("utf-8")
    return json.loads(raw)


def focused_title():
    out = subprocess.run(DBUS + ["com.bitstreamhq.Argus.GetFocusedWindow"], capture_output=True, text=True).stdout
    parts = out.split("'")
    return parts[1] if len(parts) > 1 else ""


def tree(title):
    return subprocess.run([AGENT, "tree", "--window", title], capture_output=True, text=True).stdout


def gs(schema, key):
    return subprocess.run(["gsettings", "get", schema, key], capture_output=True, text=True).stdout.strip()


def odt(path):
    with zipfile.ZipFile(path) as z:
        return z.read("content.xml").decode("utf-8")


def reset_folder():
    shutil.rmtree(B, ignore_errors=True)
    os.makedirs(os.path.join(B, "alpha"))
    open(os.path.join(B, "readme.txt"), "w").write("Scratch folder for Argus benchmark. Safe to delete.\n")


def close(title, keys):
    for w in wins():
        if title.lower() in w["title"].lower():
            subprocess.run(DBUS + ["com.bitstreamhq.Argus.ActivateWindow", str(w["id"])], capture_output=True)
            time.sleep(0.6)
            if title.lower() in focused_title().lower():
                subprocess.run([AGENT, "key", keys], capture_output=True)
                time.sleep(1.0)
            else:
                print(f"   (not closing: focus is '{focused_title()}', expected '{title}')")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", default="")
    ap.add_argument("--runs", type=int, default=1)
    a = ap.parse_args()
    tasks = json.load(open(os.path.join(HERE, "real_tasks.json"), encoding="utf-8"))
    if a.only:
        tasks = [t for t in tasks if t["id"] in set(a.only.split(","))]
    out = open(os.path.join(HERE, "results.jsonl"), "a", encoding="utf-8")
    passed = total = 0
    for t in tasks:
        for run in range(1, a.runs + 1):
            reset_folder()
            saved = gs(*t["restore"]) if "restore" in t else None
            t0 = time.time()
            try:
                r = subprocess.run([AGENT, "run", t["task"]], input="n\n", capture_output=True, text=True,
                                   timeout=t.get("timeout", 300))
                log = r.stdout + r.stderr
            except subprocess.TimeoutExpired as e:
                log = (e.stdout or b"").decode() if isinstance(e.stdout, bytes) else (e.stdout or "") + "\nTIMEOUT"
            secs = time.time() - t0
            time.sleep(1.5)
            try:
                ok = bool(eval(t["check"], {"os": os, "B": B, "wins": wins(), "tree": tree, "gs": gs, "odt": odt}))
            except Exception as e:
                ok = False
                log += f"\ncheck error: {e}"
            close(t["close_title"], t.get("close_keys", "alt+F4"))
            if saved is not None:
                subprocess.run(["gsettings", "set", *t["restore"], saved])
            cost = next((l for l in log.splitlines() if l.startswith("— ") and "tokens" in l), "")
            total += 1
            passed += ok
            print(f"{t['id']} {t['app']:<12} run{run}: {'PASS' if ok else 'FAIL'}  {secs:5.1f}s  {cost}", flush=True)
            out.write(json.dumps({"id": t["id"], "run": run, "ok": ok, "secs": round(secs, 1), "cost_line": cost,
                                  "time": time.strftime("%Y-%m-%d %H:%M"), "tail": log[-1500:]}, ensure_ascii=False) + "\n")
            out.flush()
    shutil.rmtree(B, ignore_errors=True)
    print(f"\n{passed}/{total} passed ({100 * passed / max(total, 1):.0f}%)")


if __name__ == "__main__":
    main()
