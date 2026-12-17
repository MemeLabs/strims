// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from "assert";
import { readFileSync, readdirSync } from "fs";
import path from "path";

import { expandVocab } from "./domains";
import { hovered } from "./hover";
import { channelOf, clickable, clicked, legendHit, toggled, withHidden } from "./legend";
import type { Found, SceneItem, Toggles } from "./legend";
import type { Value } from "./sel";
import { config } from "./theme";

type Spec = Record<string, unknown>;

const VIEWS = path.join(__dirname, "../../../../hack/console/views");

const line = (color: Spec, extra: Spec = {}): Spec => ({
  mark: "line",
  encoding: {
    x: { field: "t", type: "quantitative" },
    y: { field: "v", type: "quantitative" },
    color: { type: "nominal", ...color },
  },
  ...extra,
});

/** Two panels, each its own colour legend of `s`, but the second's a layer. */
const twoPanels = (): Spec => ({
  vconcat: [line({ field: "s" }), { layer: [line({ field: "s" })] }],
  resolve: { scale: { color: "independent" }, legend: { color: "independent" } },
});

const rows: Spec[] = [];
for (let t = 0; t < 4; t++)
  for (const s of ["b", "a", "c"]) rows.push({ t, s, v: s === "c" ? 100 * t : t });

const at = (spec: Spec, ...path: (string | number)[]): Spec => {
  let s: unknown = spec;
  for (const k of path) s = (s as Record<string | number, unknown>)[k];
  return s as Spec;
};

const quiet = (warnings: string[]) => {
  const logger = {
    level: () => logger,
    info: () => logger,
    debug: () => logger,
    warn: (...a: unknown[]) => (warnings.push(a.join(" ")), logger),
    error: (...a: unknown[]) => (warnings.push(a.join(" ")), logger),
  };
  return logger;
};

/** A scenegraph's node: a mark (its role) and its items, or an item and its marks. */
interface Node {
  role?: string;
  items?: Node[];
}

/** The items of a view's marks of `role`. */
const itemsOf = (view: { scenegraph: () => unknown }, role: string): SceneItem[] => {
  const out: SceneItem[] = [];
  const walk = (n: Node) => {
    if (n.role === role) out.push(...((n.items ?? []) as SceneItem[]));
    for (const c of n.items ?? []) walk(c);
  };
  walk((view.scenegraph() as { root: Node }).root);
  return out;
};

/** The compiled chart of `spec` with `toggles`, as VegaChart draws it, and its legends. */
const compiled = async (spec: Spec, toggles: Toggles, data: Spec[] = []) => {
  const { compile } = await import("vega-lite");
  const expanded = expandVocab(spec);
  const warnings: string[] = [];
  const vg = compile(
    { ...hovered(withHidden(expanded, toggles)), data: { values: data }, config } as never,
    { logger: quiet(warnings) }
  ).spec as unknown as Spec;
  const found = clickable(vg, expanded, toggles);
  return { vg, found, warnings, expanded };
};

describe("legend", () => {
  it("shows an entry's series alone, then all again; a ctrl-click hides or shows one", () => {
    const all = ["a", "b", "c"];
    assert.deepStrictEqual(toggled(all, [], "b", true), ["a", "c"]);
    assert.deepStrictEqual(toggled(all, ["a", "c"], "b", true), []);
    assert.deepStrictEqual(toggled(all, ["a", "c"], "a", true), ["b", "c"]);
    assert.deepStrictEqual(toggled(all, [], "b", false), ["b"]);
    assert.deepStrictEqual(toggled(all, ["b"], "b", false), []);
    assert.deepStrictEqual(toggled(all, ["b"], "c", false), ["b", "c"]);
  });

  it("reads a legend's channel from its scale's name", () => {
    assert.strictEqual(channelOf("color"), "color");
    assert.strictEqual(channelOf("concat_0_color"), "color");
    assert.strictEqual(channelOf("concat_1_concat_0_strokeDash"), "strokeDash");
    assert.strictEqual(channelOf("concat_0_stroke"), "stroke");
    assert.strictEqual(channelOf("concat_0_y"), null);
  });

  it("filters a hidden series out of its legend's panel alone, and keeps every legend's domain", () => {
    const spec = twoPanels();
    const none = { concat_0_color: { scope: "0", values: ["a", "b", "c"], hidden: [] } };
    assert.strictEqual(withHidden(spec, none), spec);
    const out = withHidden(spec, {
      concat_0_color: { scope: "0", values: ["a", "b", "c"], hidden: ["c"] },
      concat_1_color: { scope: "1", values: ["a", "b", "c"], hidden: [] },
    });
    assert.deepStrictEqual(at(out, "vconcat", 0, "transform"), [
      { filter: 'indexof(["c"], datum["s"]) < 0' },
    ]);
    assert.deepStrictEqual(at(out, "vconcat", 0, "encoding", "color", "scale"), {
      domain: { unionWith: ["a", "b", "c"] },
    });
    assert.strictEqual(at(out, "vconcat", 1).transform, undefined);
    assert.deepStrictEqual(at(out, "vconcat", 1, "layer", 0, "encoding", "color", "scale"), {
      domain: { unionWith: ["a", "b", "c"] },
    });
  });

  it("filters in the layers that make the field, and leaves a given domain", () => {
    const spec = {
      layer: [
        line(
          { field: "k", scale: { domain: ["x", "y"], range: ["#000", "#fff"] } },
          { transform: [{ calculate: "datum.s + '!'", as: "k" }] }
        ),
        { mark: "rule", encoding: { y: { datum: 1 } } },
      ],
    };
    const out = withHidden(spec, { color: { scope: "", values: ["x", "y"], hidden: ["x"] } });
    assert.strictEqual(out.transform, undefined);
    assert.deepStrictEqual(at(out, "layer", 0, "transform"), [
      { calculate: "datum.s + '!'", as: "k" },
      { filter: 'indexof(["x"], datum["k"]) < 0' },
    ]);
    assert.deepStrictEqual(at(out, "layer", 0, "encoding", "color", "scale", "domain"), ["x", "y"]);
  });

  it("hides a shared legend's series in every panel that encodes its field", () => {
    const spec = { vconcat: [line({ field: "s" }), line({ field: "s" }), line({ field: "r" })] };
    // The scale is shared across fields s and r: no one field to filter.
    assert.strictEqual(
      withHidden(spec, { color: { scope: "", values: ["a", "b"], hidden: ["a"] } }),
      spec
    );
    const one = { vconcat: [line({ field: "s" }), line({ field: "s" })] };
    const both = withHidden(one, { color: { scope: "", values: ["a", "b"], hidden: ["a"] } });
    const filter = [{ filter: 'indexof(["a"], datum["s"]) < 0' }];
    assert.deepStrictEqual(at(both, "vconcat", 0, "transform"), filter);
    assert.deepStrictEqual(at(both, "vconcat", 1, "transform"), filter);
    // One explicit domain for the shared scale.
    assert.deepStrictEqual(at(both, "vconcat", 0, "encoding", "color", "scale"), {
      domain: { unionWith: ["a", "b"] },
    });
    assert.strictEqual(at(both, "vconcat", 1, "encoding", "color").scale, undefined);
  });

  it("leaves hidden series out of the cursor's tooltip rows", () => {
    const pivot = { pivot: "s", value: "v", groupby: ["t"] };
    const spec = {
      hover: { x: "t" },
      vconcat: [
        { ...line({ field: "s" }), hover: { tooltip: [{ field: "a" }], transform: [pivot] } },
      ],
    };
    const out = hovered(
      withHidden(spec, { color: { scope: "", values: ["a", "b", "c"], hidden: ["c"] } })
    );
    const tooltip = (at(out, "vconcat", 0, "layer") as unknown as Spec[]).find(
      (l) => l.name === "hover_0"
    );
    assert.deepStrictEqual(tooltip?.transform, [
      { filter: 'indexof(["c"], datum["s"]) < 0' },
      pivot,
    ]);
  });

  it("toggles nothing by a gradient or a legend of null", async () => {
    const spec = {
      vconcat: [
        line({ field: "v", type: "quantitative" }),
        line({ field: "s", legend: null }),
        line({ field: "s" }),
      ],
      resolve: { scale: { color: "independent" }, legend: { color: "independent" } },
    };
    const { found } = await compiled(spec, {});
    assert.deepStrictEqual(found, [{ scale: "concat_2_color", scope: "2" }]);
  });

  it("draws a hidden series' entry dimmed in its colour, without its rows, and reads a click on an entry", async () => {
    const vega = await import("vega");
    const spec = twoPanels();
    const draw = async (toggles: Toggles) => {
      const { vg, found, warnings, expanded } = await compiled(spec, toggles, rows);
      assert.deepStrictEqual(warnings, []);
      const view = new vega.View(vega.parse(vg), { renderer: "none" });
      await view.runAsync();
      return { view, found, expanded };
    };
    const before = await draw({});
    assert.deepStrictEqual(before.found, [
      { scale: "concat_0_color", scope: "0" },
      { scale: "concat_1_color", scope: "1" },
    ]);
    const colours = (v: typeof before.view) =>
      (v.scale("concat_0_color") as unknown as { domain: () => unknown[] }).domain();
    const y = (v: typeof before.view) =>
      (v.scale("concat_0_y") as unknown as { domain: () => unknown[] }).domain();
    assert.deepStrictEqual(colours(before.view), ["a", "b", "c"]);
    assert.deepStrictEqual(y(before.view), [0, 300]);

    const entries = (v: typeof before.view): SceneItem[] => [
      ...itemsOf(v, "legend-symbol"),
      ...itemsOf(v, "legend-label"),
    ];
    const symbol = entries(before.view).find(
      (i) => i.mark?.role === "legend-symbol" && (i.datum as Spec).value === "c"
    );
    assert.ok(symbol);
    assert.strictEqual((symbol.mark as { interactive?: boolean }).interactive, true);
    const hit = legendHit(symbol, before.expanded);
    assert.deepStrictEqual(hit, { scale: "concat_0_color", scope: "0", value: "c" });
    const domain = (s: string) =>
      (before.view.scale(s) as unknown as { domain: () => unknown[] }).domain();
    const toggles = clicked({}, hit, false, before.found, domain);
    assert.deepStrictEqual(toggles, {
      concat_0_color: { scope: "0", values: ["a", "b", "c"], hidden: ["c"] },
      concat_1_color: { scope: "1", values: ["a", "b", "c"], hidden: [] },
    });

    const after = await draw(toggles);
    assert.deepStrictEqual(colours(after.view), ["a", "b", "c"]);
    assert.deepStrictEqual(y(after.view), [0, 3]);
    const opacity = (v: Value) =>
      entries(after.view)
        .filter((i) => (i.datum as Spec).value === v && legendHit(i, after.expanded)?.scope === "0")
        .map((i) => (i as { opacity?: number }).opacity);
    assert.deepStrictEqual(opacity("c"), [0.3, 0.3]);
    assert.deepStrictEqual(opacity("a"), [1, 1]);
  });

  it("finds a shared legend outside any panel", async () => {
    const vega = await import("vega");
    const { vg, expanded } = await compiled(
      { vconcat: [line({ field: "s" }), line({ field: "s" })] },
      {},
      rows
    );
    const view = new vega.View(vega.parse(vg), { renderer: "none" });
    await view.runAsync();
    const hit = legendHit(itemsOf(view, "legend-label")[0], expanded);
    assert.deepStrictEqual(hit, { scale: "color", scope: "", value: "a" });
  });

  it("compiles every saved view without a warning with each of its legends' series hidden", async () => {
    const files = readdirSync(VIEWS).filter((f) => f.endsWith(".vl.json"));
    assert.ok(files.length > 0);
    const all: (Found & { view: string })[] = [];
    for (const f of files) {
      const spec = JSON.parse(readFileSync(path.join(VIEWS, f), "utf8")) as Spec;
      const { found } = await compiled(spec, {});
      all.push(...found.map((x) => ({ ...x, view: f })));
      const toggles: Toggles = Object.fromEntries(
        found.map(({ scale, scope }) => [scale, { scope, values: ["x", "y"], hidden: ["x"] }])
      );
      const { warnings, found: again } = await compiled(spec, toggles);
      assert.deepStrictEqual(warnings, [], f);
      assert.deepStrictEqual(again, found, f);
    }
    const has = (view: string, scale: RegExp, scope?: string) =>
      all.some(
        (x) => x.view === view && scale.test(x.scale) && (scope === undefined || x.scope === scope)
      );
    assert.ok(has("run_overlay.vl.json", /^strokeDash$/, ""), "run_overlay's dash legend toggles");
    assert.ok(has("fleet_run.vl.json", /^concat_\d+_color$/), "fleet_run's legends toggle");
    assert.ok(has("playback.vl.json", /^color$/, ""), "playback's shared legend toggles");
  });
});
