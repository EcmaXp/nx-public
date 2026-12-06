#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = [
#     "pydantic>=2.12",
#     "toon-format[pydantic]>=1.1",
#     "typer>=0.20",
# ]
# ///
"""Benchmark session-history search tools against hand-labelled queries."""

from __future__ import annotations

import json
import math
import re
import shutil
import statistics
import subprocess
import time
import tomllib
from collections import defaultdict
from pathlib import Path
from typing import Annotated

import typer
from pydantic import BaseModel
from toon_format import encode

app = typer.Typer(pretty_exceptions_enable=False, add_completion=False)

UUID_PREFIX = re.compile(r"\b([0-9a-f]{8})-[0-9a-f]{4}-")
LRM_REF = re.compile(r"\b([0-9a-f]{8}):\d+")
TOP_K = 10
PYTHON = shutil.which("python3") or "python3"


class Query(BaseModel):
    id: str
    cat: str
    q: str
    gold: list[str]
    file: str | None = None


class Run(BaseModel):
    sessions: list[str]
    bytes: int
    ms: float


class Outcome(BaseModel):
    arm: str
    query: str
    cat: str
    rank: int | None
    bytes: int
    ms: float


class Context(BaseModel):
    corpus: Path
    lrm: Path | None
    lrm_env: dict[str, str]
    ctx_bin: Path | None
    ctx_root: Path | None
    ctx_home: Path | None
    cue_project: Path | None
    nxm: Path | None
    nxm_db: Path | None


def timed(cmd: list[str], env: dict[str, str] | None = None) -> tuple[str, float]:
    start = time.perf_counter()
    out = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    return out.stdout, (time.perf_counter() - start) * 1000


def distinct(seq: list[str]) -> list[str]:
    return list(dict.fromkeys(seq))


def words_of(text: str) -> list[str]:
    return [w for w in re.split(r"\s+", text) if len(w) >= 2]


def session_of(path: Path, projects: Path) -> str:
    rel = path.relative_to(projects).parts
    return rel[1][:8] if len(rel) > 2 else rel[-1][:8]


def arm_rg(ctx: Context, query: Query) -> Run:
    projects = ctx.corpus / ".claude" / "projects"
    words = words_of(query.q)
    pattern_args = [arg for w in words for arg in ("-e", w)]
    _, ms = timed(["rg", "-i", "-F", "-l", *pattern_args, str(projects)])
    scores: dict[Path, list[float]] = defaultdict(lambda: [0.0, 0.0])
    for word in words:
        counts, _ = timed(["rg", "-i", "-F", "-c", word, str(projects)])
        for line in counts.splitlines():
            path, _, count = line.rpartition(":")
            score = scores[Path(path)]
            score[0] += 1
            score[1] += math.log1p(int(count))
    ranked = sorted(scores, key=lambda p: scores[p], reverse=True)
    shown, _ = timed(["rg", "-i", "-F", *pattern_args, str(projects)])
    return Run(
        sessions=distinct([session_of(p, projects) for p in ranked])[:TOP_K],
        bytes=len(shown.encode()),
        ms=ms,
    )


def lrm_cmd(ctx: Context, *args: str) -> list[str]:
    return [PYTHON, "-I", str(ctx.lrm), *args]


def arm_lrm(ctx: Context, query: Query) -> Run:
    out, ms = timed(
        lrm_cmd(ctx, "search", *query.q.split(), "-k", str(TOP_K)), ctx.lrm_env
    )
    return Run(
        sessions=distinct(LRM_REF.findall(out))[:TOP_K], bytes=len(out.encode()), ms=ms
    )


CUE_SNIPPET = """
import json, sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from lr_memory import cue
found = cue.turns(sys.argv[2], "none", Path(sys.argv[3]))
print(json.dumps({"refs": [x["ref"] for x in found], "text": cue.render(found, sys.argv[2]) if found else ""}))
"""


def arm_lrm_cue(ctx: Context, query: Query) -> Run:
    scripts = str(ctx.lrm.parent)
    out, ms = timed(
        [PYTHON, "-I", "-c", CUE_SNIPPET, scripts, query.q, str(ctx.cue_project)],
        ctx.lrm_env,
    )
    data = json.loads(out or '{"refs": [], "text": ""}')
    return Run(
        sessions=distinct([r[:8] for r in data["refs"]]),
        bytes=len(data["text"].encode()),
        ms=ms,
    )


def ctx_cmd(ctx: Context, opts: list[str], positional: list[str]) -> list[str]:
    base = [
        str(ctx.ctx_bin),
        "--data-root",
        str(ctx.ctx_root),
        "search",
        "--limit",
        str(TOP_K),
        "--refresh",
        "off",
    ]
    return [*base, *opts, *(["--", *positional] if positional else [])]


def ctx_sessions(raw: str) -> list[str]:
    results = json.loads(raw or "{}").get("results", [])
    sessions = []
    for result in results:
        own = result.get("provider_session_id") or ""
        sessions.append(
            " ".join(distinct([own[:8], *UUID_PREFIX.findall(json.dumps(result))]))
        )
    return sessions


def run_ctx(ctx: Context, opts: list[str], positional: list[str]) -> Run:
    env = {"HOME": str(ctx.ctx_home), "PATH": "/usr/bin:/bin"}
    text, ms = timed(ctx_cmd(ctx, opts, positional), env)
    raw, _ = timed(ctx_cmd(ctx, [*opts, "--format", "json"], positional), env)
    return Run(sessions=ctx_sessions(raw), bytes=len(text.encode()), ms=ms)


def arm_ctx(ctx: Context, query: Query) -> Run:
    return run_ctx(ctx, [], [query.q])


def arm_ctx_hybrid(ctx: Context, query: Query) -> Run:
    return run_ctx(ctx, ["--backend", "hybrid"], [query.q])


def arm_ctx_semantic(ctx: Context, query: Query) -> Run:
    return run_ctx(ctx, ["--backend", "semantic"], [query.q])


def arm_ctx_file(ctx: Context, query: Query) -> Run:
    return run_ctx(ctx, ["--file", f"{Path.home()}/nx/{query.file}"], [])


def run_nxm(ctx: Context, args: list[str]) -> Run:
    env = {
        "HOME": str(ctx.corpus),
        "PATH": "/usr/bin:/bin",
        "NX_MEMORY_DB": str(ctx.nxm_db),
    }
    text, ms = timed([str(ctx.nxm), "search", *args], env)
    raw, _ = timed([str(ctx.nxm), "search", "--no-index", "--json", *args], env)
    hits = json.loads(raw or '{"hits": []}')["hits"]
    return Run(
        sessions=[" ".join(distinct([h["root"][:8], h["session"][:8]])) for h in hits],
        bytes=len(text.encode()),
        ms=ms,
    )


def arm_nxm(ctx: Context, query: Query) -> Run:
    return run_nxm(ctx, ["--", *query.q.split()])


def arm_nxm_file(ctx: Context, query: Query) -> Run:
    return run_nxm(ctx, ["--file", query.file])


def rank_of(run: Run, gold: list[str]) -> int | None:
    for i, entry in enumerate(run.sessions, 1):
        if any(g in entry.split() for g in gold):
            return i
    return None


def measure(arm, ctx: Context, query: Query, runs: int) -> Run:
    samples = [arm(ctx, query) for _ in range(runs)]
    return samples[0].model_copy(
        update={"ms": statistics.median(s.ms for s in samples)}
    )


def percentile(values: list[float], p: float) -> float:
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, round(p * (len(ordered) - 1)))]


def summarize(outcomes: list[Outcome]) -> list[dict]:
    rows = []
    for arm in distinct([o.arm for o in outcomes]):
        mine = [o for o in outcomes if o.arm == arm]
        ranks = [o.rank for o in mine]
        rows.append(
            {
                "arm": arm,
                "n": len(mine),
                "hit1": round(sum(r == 1 for r in ranks) / len(mine), 2),
                "hit3": round(
                    sum(r is not None and r <= 3 for r in ranks) / len(mine), 2
                ),
                "mrr": round(sum(1 / r for r in ranks if r) / len(mine), 2),
                "p50_ms": round(percentile([o.ms for o in mine], 0.5)),
                "p95_ms": round(percentile([o.ms for o in mine], 0.95)),
                "median_bytes": round(statistics.median(o.bytes for o in mine)),
            }
        )
    return rows


def by_category(outcomes: list[Outcome]) -> list[dict]:
    rows = []
    for cat in distinct([o.cat for o in outcomes]):
        row: dict = {"cat": cat}
        for arm in distinct([o.arm for o in outcomes]):
            mine = [o for o in outcomes if o.cat == cat and o.arm == arm]
            if mine:
                row[arm] = (
                    f"{sum(o.rank is not None and o.rank <= 3 for o in mine)}/{len(mine)}"
                )
        rows.append(row)
    return rows


ARMS = {
    "rg": arm_rg,
    "lrm": arm_lrm,
    "lrm-cue": arm_lrm_cue,
    "ctx": arm_ctx,
    "ctx-hybrid": arm_ctx_hybrid,
    "ctx-semantic": arm_ctx_semantic,
    "ctx-file": arm_ctx_file,
    "nxm": arm_nxm,
    "nxm-file": arm_nxm_file,
}


def applies(arm: str, query: Query) -> bool:
    return {
        "lrm-cue": query.cat == "cue",
        "ctx-file": query.file is not None,
        "nxm-file": query.file is not None,
    }.get(arm, True)


@app.command()
def main(
    queries: Annotated[Path, typer.Option(help="TOML file of [[q]] entries")],
    corpus: Annotated[
        Path, typer.Option(help="home folder holding .claude/projects and .codex")
    ],
    lrm: Annotated[Path | None, typer.Option(help="lr-memory's scripts/lrm.py")] = None,
    lrm_data: Annotated[Path | None, typer.Option()] = None,
    ctx_bin: Annotated[Path | None, typer.Option()] = None,
    ctx_root: Annotated[Path | None, typer.Option()] = None,
    cue_project: Annotated[
        Path | None, typer.Option(help="transcript folder the cue searches")
    ] = None,
    nxm: Annotated[Path | None, typer.Option(help="nxm (nx-memory) binary")] = None,
    nxm_db: Annotated[Path | None, typer.Option(help="nxm index file")] = None,
    arms: Annotated[str, typer.Option()] = "rg,lrm,lrm-cue,ctx,ctx-file,nxm,nxm-file",
    runs: Annotated[int, typer.Option()] = 3,
    out: Annotated[Path | None, typer.Option(help="also write the tables here")] = None,
) -> None:
    """Run every arm on every query and print hit rates, latency and output size."""
    ctx = Context(
        corpus=corpus,
        lrm=lrm,
        lrm_env={
            "HOME": str(corpus),
            "PATH": "/usr/bin:/bin",
            "LR_MEMORY_DATA": str(lrm_data),
            "LR_MEMORY_TRANSCRIPTS": str(corpus / ".claude" / "projects"),
        },
        ctx_bin=ctx_bin,
        ctx_root=ctx_root,
        ctx_home=corpus,
        cue_project=cue_project,
        nxm=nxm,
        nxm_db=nxm_db,
    )
    loaded = [Query(**q) for q in tomllib.loads(queries.read_text())["q"]]
    outcomes = []
    for arm in arms.split(","):
        for query in loaded:
            if applies(arm, query):
                run = measure(ARMS[arm], ctx, query, runs)
                outcomes.append(
                    Outcome(
                        arm=arm,
                        query=query.id,
                        cat=query.cat,
                        rank=rank_of(run, query.gold),
                        bytes=run.bytes,
                        ms=run.ms,
                    )
                )
    per_query = [
        {"query": q.id, **{o.arm: (o.rank or "-") for o in outcomes if o.query == q.id}}
        for q in loaded
    ]
    report = encode(
        {
            "summary": summarize(outcomes),
            "hit3_by_category": by_category(outcomes),
            "rank_by_query": per_query,
        }
    )
    print(report)
    if out:
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(report + "\n")


if __name__ == "__main__":
    app()
