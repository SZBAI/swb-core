"""Training-path BatchEnv throughput benchmark.

Uses the same random-legal-action workload described in the README:
`step_rl_into` with obs_v3, oracle observations, and the anti-loop mask.

    python -B tools/rl_bench.py --envs 2048 --threads 16 --steps 1000
"""

from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path

import numpy as np

CORE = Path(__file__).resolve().parents[1]


def parse_args() -> argparse.Namespace:
    ap = argparse.ArgumentParser()
    ap.add_argument("--envs", type=int, default=2048)
    ap.add_argument("--threads", type=int, default=16)
    ap.add_argument("--steps", type=int, default=1000)
    ap.add_argument("--repeat", type=int, default=1)
    ap.add_argument("--module-dir", type=Path, default=CORE / "python", help=argparse.SUPPRESS)
    return ap.parse_args()


def run(envs: int, threads: int, steps: int, seed: int) -> dict:
    import swb_core

    swb_core.load_bundle(str(CORE / "data" / "bundle.json"))
    decks = json.loads((CORE / "data" / "decks" / "fixtures.json").read_text(encoding="utf-8"))
    pairs, seeds = [], []
    for i in range(envs):
        a = decks[i % len(decks)]
        b = decks[(i * 3 + 1) % len(decks)]
        pairs.append((a["card_ids"], a["class_id"], b["card_ids"], b["class_id"]))
        seeds.append(i + 1)

    env = swb_core.BatchEnv(pairs, seeds, threads)
    width = swb_core.ACTION_SIZE
    obs = np.zeros(envs * swb_core.OBS_V3_SIZE, dtype=np.uint8)
    oracle = np.zeros(envs * swb_core.ORACLE_OBS_SIZE, dtype=np.uint8)
    mask = np.zeros(envs * width, dtype=np.uint8)
    rew = np.zeros(envs, dtype=np.float32)
    done = np.zeros(envs, dtype=np.uint8)
    dp = np.zeros(envs, dtype=np.uint8)
    env.reset_rl_into(obs, oracle, mask, dp)

    rng = np.random.default_rng(seed)
    mask2 = mask.reshape(envs, width)
    tables = [rng.integers(1, 256, size=mask2.shape, dtype=np.uint8) for _ in range(8)]
    actions = np.zeros(envs, dtype=np.int64)
    finished = 0
    engine_s = 0.0
    action_s = 0.0

    t0 = time.perf_counter()
    for k in range(steps):
        ta = time.perf_counter()
        np.argmax(mask2 * tables[k % 8], axis=1, out=actions)
        action_s += time.perf_counter() - ta
        t1 = time.perf_counter()
        env.step_rl_into(actions, obs, oracle, mask, rew, done, dp)
        engine_s += time.perf_counter() - t1
        finished += int(done.sum())

    dt = time.perf_counter() - t0
    total = envs * steps
    errs = np.bincount(np.frombuffer(bytes(env.errors()), dtype=np.uint8).astype(np.int64), minlength=4)
    return {
        "envs": envs,
        "threads": env.threads,
        "steps": total,
        "seconds": dt,
        "steps_per_sec": total / dt,
        "engine_steps_per_sec": total / engine_s,
        "engine_seconds": engine_s,
        "action_seconds": action_s,
        "episodes_finished": finished,
        "episodes_total": sum(env.episodes()),
        "episodes_per_sec": finished / dt,
        "error_codes_last_step": errs.tolist(),
    }


def main() -> None:
    args = parse_args()
    sys.path.insert(0, str(args.module_dir))
    print(json.dumps([run(args.envs, args.threads, args.steps, i) for i in range(args.repeat)], indent=2))


if __name__ == "__main__":
    main()
