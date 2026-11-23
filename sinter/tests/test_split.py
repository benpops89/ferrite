import json
from pathlib import Path

import numpy as np
import pytest

from train_congestion import (
    GRID,
    Sample,
    indices_from_split,
    load_samples,
    read_split,
    stratified_split,
    write_split,
)


def make_sample(path: Path, density: float, seed: int = 0) -> None:
    rng = np.random.default_rng(seed)
    x = rng.random((3, GRID, GRID), dtype=np.float32)
    y = np.zeros((1, GRID, GRID), dtype=np.float32)
    side = max(1, int(round((density * GRID * GRID) ** 0.5)))
    y[:, :side, :side] = 1.0
    np.savez(path, x=x, y=y)


def samples(tmp_path: Path, densities: list[float]) -> list[Sample]:
    data = tmp_path / "data"
    data.mkdir()
    for i, density in enumerate(densities):
        make_sample(data / f"board_{i:03d}.npz", density, seed=i)
    return load_samples(data)


def test_duplicate_tensors_collapse_to_one_sample(tmp_path):
    data = tmp_path / "data"
    data.mkdir()
    make_sample(data / "a.npz", 0.03, seed=1)
    make_sample(data / "b.npz", 0.03, seed=1)

    loaded = load_samples(data)

    assert len(loaded) == 1
    assert loaded[0].path.name == "a.npz"


def test_every_density_stratum_gets_validation_samples(tmp_path):
    loaded = samples(tmp_path, [0.005, 0.005, 0.015, 0.015, 0.03, 0.03, 0.03, 0.07, 0.07, 0.15])

    train_idx, val_idx = stratified_split(loaded, val_fraction=0.2, seed=0)

    val_strata = {loaded[i].stratum for i in val_idx}
    assert val_strata == {0, 1, 2, 3, 4}
    assert train_idx
    assert set(train_idx).isdisjoint(val_idx)


def test_split_is_deterministic_and_disjoint(tmp_path):
    loaded = samples(tmp_path, [0.005] * 5 + [0.03] * 10 + [0.15] * 5)

    a = stratified_split(loaded, val_fraction=0.2, seed=7)
    b = stratified_split(loaded, val_fraction=0.2, seed=7)
    c = stratified_split(loaded, val_fraction=0.2, seed=8)

    assert a == b
    assert a != c
    assert {loaded[i].digest for i in a[0]}.isdisjoint(loaded[i].digest for i in a[1])


def test_split_manifest_round_trips(tmp_path):
    loaded = samples(tmp_path, [0.005, 0.015, 0.03, 0.07, 0.15, 0.03])
    train_idx, val_idx = stratified_split(loaded, val_fraction=0.2, seed=3)
    path = tmp_path / "split.json"

    write_split(path, loaded, train_idx, val_idx, seed=3, val_fraction=0.2)
    split = read_split(path)
    back_train, back_val = indices_from_split(split, loaded)

    assert [loaded[i].path.name for i in back_train] == [loaded[i].path.name for i in train_idx]
    assert [loaded[i].path.name for i in back_val] == [loaded[i].path.name for i in val_idx]


def test_split_manifest_rejects_a_tampered_hash(tmp_path):
    loaded = samples(tmp_path, [0.03, 0.03, 0.07, 0.07])
    train_idx, val_idx = stratified_split(loaded, val_fraction=0.2, seed=0)
    path = tmp_path / "split.json"
    write_split(path, loaded, train_idx, val_idx, seed=0, val_fraction=0.2)

    split = read_split(path)
    split["val"][0]["sha1"] = "not-the-real-hash"

    with pytest.raises(ValueError, match="hash"):
        indices_from_split(split, loaded)
