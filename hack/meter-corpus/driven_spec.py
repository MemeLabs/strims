# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The candidate-driven set: DEV's settings recorded again with a candidate
meter driving every node, so that the frozen gate is checked where the
meter's own readings steer what it is handed. Constants, as the corpus's:
SPEC_SHA is the sha256 of `runs()`.

Its runs are every DEV run of the corpus's and the supplement's that main
drives (exp `push-read`; the uplink meter's repeats are of the same
settings): each family, place, stack, bucket and setting of DEV's, the phase
too, at the seed of SEEDS in its DEV seed's place, with STRIMS_SIM_EXP set to
EXP: PUSH_READs as the corpus has them, and DRIVER, the candidate meter at
every node. Their split is `driven`: recorded by `corpus.py --driven` into a
private directory and inputs of their own (harness.py), never DEV's, and
scored by `replay.py driven` alone (scorer.py), of the candidate that drove
them.

All of DEV's settings, and not a share of them: DEV's thinnest gated group
(filled leaves) is in about one run in fifteen, so half of them would hold it
near scores.MIN_RUNS, and a candidate driving moves which nodes forward and
which fill.
"""

import corpus_spec
import supplement_spec

SPLIT = "driven"
# The kind of meter that drives, as the sim's STRIMS_SIM_EXP names it ...
DRIVER = "carried-meter"
# ... as `meter_bench capture` counts the readings it answered, which follow
# a node's picks: a recorded run with a reading of another meter is refused.
METER = "carried"
# Where the driving commit names the candidate its driver runs, and the
# candidates' source (the registry and each candidate's file): a driven use
# scores that candidate alone, at a commit of the same source (scorer.py).
DRIVER_SOURCE = "crates/strims-ppspp/src/upload_meter.rs"
DRIVER_NAME = r'pub const CARRIED: &str = "([^"]*)";'
CANDIDATE_SOURCE = "crates/strims-ppspp/src/candidate_meter"
EXP = f"{corpus_spec.MAIN},{DRIVER}"
SEEDS = tuple(range(corpus_spec.DRIVEN_SEED, corpus_spec.DRIVEN_SEED + len(corpus_spec.SPLITS["dev"])))
SPLITS = {SPLIT: SEEDS}
# The commit its binaries' must hold: the sim writes the link figures
# (STRIMS_SIM_CORPUS_LINK) and has every scenario of the supplement's; it
# holds harness.REQUIRED_COMMIT.
REQUIRED_COMMIT = "5aded9ffcccc3a4f952985524efabe0ebbf14777"
ROLES = {**corpus_spec.ROLES, **supplement_spec.ROLES}


def dev_name(run):
    """The name of the DEV run whose settings `run` has."""
    return f"dev/{run.family}/{run.i}/{corpus_spec.MAIN}"


def runs():
    """Every run of the set."""
    dev = [r for r in corpus_spec.split_runs("dev") + supplement_spec.runs()
           if r.split == "dev" and r.exp == corpus_spec.MAIN]
    place = corpus_spec.SPLITS["dev"]
    return [corpus_spec.Run(SPLIT, r.family, r.i, r.stack, r.bucket, SEEDS[place.index(r.seed)], EXP, dict(r.env),
                            r.held_up, r.held_kbit, r.variant) for r in dev]


SPEC_SHA = "16f7340c067c888f0c2ec0c70aee35491da725f75052ef7a11278f5e0a901bd9"
