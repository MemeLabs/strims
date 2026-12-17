// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Series a chart's legends hide, as Grafana's do: a click on an entry shows its series alone (on
 * the one shown, all of them again), a ctrl- or cmd-click hides or shows it. A hidden series' rows
 * leave the panels its legend covers, and its entry stays in the legend, dimmed, in its colour.
 *
 * A legend is named by its scale's name in the compiled chart, and covers a panel path (sel.ts's,
 * "" for the whole chart): the panel its group is in, or every panel for one outside any.
 */

import { panels, pathOf, replaced, scan, transforms } from "./sel";
import type { Value } from "./sel";

type Spec = Record<string, unknown>;

const isSpec = (v: unknown): v is Spec => typeof v === "object" && v !== null && !Array.isArray(v);

/** A legend's series: its scale's domain, and those hidden. */
export interface Toggle {
  scope: string;
  values: Value[];
  hidden: Value[];
}

/** Each legend's toggle, by its scale's name. */
export type Toggles = Readonly<Record<string, Toggle>>;

/** A legend a click on its entries toggles. */
export interface Found {
  scale: string;
  scope: string;
}

/** A click on a legend's entry. */
export interface Hit extends Found {
  value: Value;
}

/** The channels whose discrete legends toggle series. */
const CHANNELS = ["color", "fill", "stroke", "strokeDash", "shape"];
/** A Vega legend's keys naming its scales, which a scenegraph legend's `datum.scales` repeats. */
const SCALE_KEYS = ["fill", "stroke", "strokeDash", "shape"];
const CHANNEL = /(?:^|_)(strokeDash|color|fill|stroke|shape)$/;
const DISCRETE = new Set(["nominal", "ordinal"]);
/** A hidden entry's opacity. */
const DIM = 0.3;

/**
 * The Vega-Lite channel a compiled scale is for, from Vega-Lite's names (`concat_0_color`).
 *
 * @param scale - a compiled scale's name
 * @returns its channel, or null for one whose legend toggles nothing
 */
export const channelOf = (scale: string): string | null => CHANNEL.exec(scale)?.[1] ?? null;

const inScope = (path: string, scope: string): boolean =>
  scope === "" || path === scope || path.startsWith(`${scope}.`);

const isValue = (v: unknown): v is Value =>
  v === null || ["string", "number", "boolean"].includes(typeof v);

const discrete = (d: unknown): d is Spec & { field: string } =>
  isSpec(d) &&
  typeof d.field === "string" &&
  !d.aggregate &&
  d.legend !== null &&
  DISCRETE.has(d.type as string);

/**
 * The field a legend's channel encodes in its panels: one discrete field with a legend, or null.
 *
 * @param spec - the chart's spec, its vocabulary expanded
 * @param scope - the panel path the legend covers
 * @param channel - its channel
 * @returns the field
 */
export const fieldOf = (spec: Spec, scope: string, channel: string): string | null => {
  const fields = new Set<string>();
  for (const p of panels(spec))
    if (inScope(p.path, scope))
      for (const l of p.layers) {
        const d = l.encoding[channel];
        if (discrete(d)) fields.add(d.field);
      }
  return fields.size === 1 ? [...fields][0] : null;
};

/** The scale a legend that names `scales` toggles by, or null. */
const scaleOf = (scales: Spec, spec: Spec, scope: string): string | null => {
  for (const k of SCALE_KEYS) {
    const s = scales[k];
    if (typeof s !== "string") continue;
    const ch = channelOf(s);
    if (ch && fieldOf(spec, scope, ch)) return s;
  }
  return null;
};

/**
 * The series shown after a click on `value`'s entry.
 *
 * @param all - the legend's values
 * @param hidden - those hidden
 * @param value - the entry clicked
 * @param alone - a plain click, else a ctrl- or cmd-click
 * @returns the values hidden after it
 */
export const toggled = (all: Value[], hidden: Value[], value: Value, alone: boolean): Value[] => {
  if (!alone)
    return hidden.includes(value) ? hidden.filter((v) => v !== value) : [...hidden, value];
  const shown = all.filter((v) => !hidden.includes(v));
  return shown.length === 1 && shown[0] === value ? [] : all.filter((v) => v !== value);
};

/** Rows whose `field` is none of `hidden`. */
const kept = (field: string, hidden: Value[]): Spec => ({
  filter: `indexof(${JSON.stringify(hidden)}, datum[${JSON.stringify(field)}]) < 0`,
});

/** Whether a layer of `s`'s data makes `field` by its own transforms. */
const makes = (s: Spec, field: string): boolean =>
  scan(transforms(s)).made.has(field) ||
  (isSpec(s.spec) && makes(s.spec, field)) ||
  (Array.isArray(s.layer) &&
    s.layer.some((c) => isSpec(c) && c.data === undefined && makes(c, field)));

/** A panel with `filter` after its transforms, else, where its layers make the field, theirs. */
const hide = (node: Spec, field: string, filter: Spec): Spec => {
  if (isSpec(node.facet) && isSpec(node.spec) && makes(node.spec, field))
    return { ...node, spec: hide(node.spec, field, filter) };
  if (
    Array.isArray(node.layer) &&
    node.layer.some((c) => isSpec(c) && c.data === undefined && makes(c, field))
  )
    return {
      ...node,
      layer: node.layer.map((c: unknown) =>
        isSpec(c) && c.data === undefined ? hide(c, field, filter) : c
      ),
    };
  return { ...node, transform: [...transforms(node), filter] };
};

/** A channel definition whose data-driven domain also holds `values`; another domain is left. */
const pin = (d: Spec, values: Value[]): Spec => {
  if (d.scale === null) return d;
  const scale = isSpec(d.scale) ? d.scale : {};
  const given = scale.domain;
  const unionWith = values.filter((v) => v !== null);
  if (given === undefined) return { ...d, scale: { ...scale, domain: { unionWith } } };
  if (isSpec(given) && Array.isArray(given.unionWith) && Object.keys(given).length === 1)
    return {
      ...d,
      scale: {
        ...scale,
        domain: { unionWith: [...new Set([...(given.unionWith as unknown[]), ...unionWith])] },
      },
    };
  return d;
};

/**
 * `s` with the first definition of each legend channel encoding `field` pinned to `values`, but
 * those in `done`, which it adds to: one explicit domain is the scale's, where two would warn.
 */
const pinned = (s: unknown, field: string, values: Value[], done: Set<string>): unknown => {
  if (Array.isArray(s)) return s.map((x) => pinned(x, field, values, done));
  if (!isSpec(s)) return s;
  const out: Spec = {};
  for (const [k, v] of Object.entries(s)) {
    if (k === "data" || k === "datum" || k === "transform") out[k] = v;
    else if (k === "encoding" && isSpec(v)) {
      const enc: Spec = { ...v };
      for (const ch of CHANNELS)
        if (!done.has(ch) && isSpec(enc[ch]) && enc[ch].field === field) {
          enc[ch] = pin(enc[ch], values);
          done.add(ch);
        }
      out[k] = enc;
    } else out[k] = pinned(v, field, values, done);
  }
  return out;
};

/**
 * `spec` without its hidden series' rows: each legend's panels filter them out, and while any is
 * hidden, each legend's domain keeps every value it had, so that entries and colours stay.
 *
 * @param spec - the chart's spec, its vocabulary expanded
 * @param toggles - its legends' toggles
 * @returns the spec drawn
 */
export const withHidden = (spec: Spec, toggles: Toggles): Spec => {
  if (!Object.values(toggles).some((t) => t.hidden.length > 0)) return spec;
  const ps = panels(spec);
  let out = spec;
  for (const [scale, t] of Object.entries(toggles)) {
    const channel = channelOf(scale);
    const field = channel && fieldOf(spec, t.scope, channel);
    if (!channel || !field) continue;
    const done = new Set<string>();
    for (const p of ps)
      if (
        inScope(p.path, t.scope) &&
        p.layers.some((l) => discrete(l.encoding[channel]) && l.encoding[channel].field === field)
      )
        out = replaced(
          out,
          p.path,
          (node) =>
            pinned(
              t.hidden.length ? hide(node, field, kept(field, t.hidden)) : node,
              field,
              t.values,
              done
            ) as Spec
        );
  }
  return out;
};

/** A legend part's update with `prop` dimmed on the hidden entries. */
const part = (encode: Spec, name: string, prop: string, base: unknown, hidden: Value[]): Spec => {
  const e = isSpec(encode[name]) ? encode[name] : {};
  const update: Spec = { ...(isSpec(e.update) ? e.update : {}), cursor: { value: "pointer" } };
  if (hidden.length > 0) {
    const was =
      update[prop] ??
      (typeof base === "number" ? { value: base } : isSpec(base) ? base : { value: 1 });
    update[prop] = [
      { test: `indexof(${JSON.stringify(hidden)}, datum.value) >= 0`, value: DIM },
      ...(Array.isArray(was) ? (was as unknown[]) : [was]),
    ];
  }
  return { ...e, interactive: true, update };
};

/**
 * The compiled chart's legends that toggle series, made clickable, their hidden entries dimmed.
 *
 * @param vg - the compiled Vega spec, changed in place
 * @param spec - the chart's spec, its vocabulary expanded
 * @param toggles - its legends' toggles
 * @returns the legends found
 */
export const clickable = (vg: Spec, spec: Spec, toggles: Toggles): Found[] => {
  const found: Found[] = [];
  const walk = (g: Spec, scope: string) => {
    for (const l of Array.isArray(g.legends) ? g.legends : []) {
      if (!isSpec(l) || l.type === "gradient") continue;
      const scale = scaleOf(l, spec, scope);
      if (!scale) continue;
      found.push({ scale, scope });
      const hidden = toggles[scale]?.hidden ?? [];
      const encode = isSpec(l.encode) ? l.encode : {};
      l.encode = {
        ...encode,
        symbols: part(encode, "symbols", "opacity", l.symbolOpacity, hidden),
        labels: part(encode, "labels", "opacity", l.labelOpacity, hidden),
      };
    }
    for (const m of Array.isArray(g.marks) ? g.marks : [])
      if (isSpec(m) && m.type === "group")
        walk(m, pathOf({ name: typeof m.name === "string" ? m.name : undefined }) ?? scope);
  };
  walk(vg, "");
  return found;
};

/** A scenegraph item, as a Vega event handler gets it. */
export interface SceneItem {
  datum?: unknown;
  mark?: { name?: string; marktype?: string; role?: string; group?: SceneItem };
}

/**
 * The legend entry a click is on.
 *
 * @param item - the item clicked
 * @param spec - the chart's spec, its vocabulary expanded
 * @returns the legend and the entry's value, or null for a click off a toggling legend's entries
 */
export const legendHit = (item: SceneItem | null | undefined, spec: Spec): Hit | null => {
  const role = item?.mark?.role;
  if (role !== "legend-symbol" && role !== "legend-label") return null;
  const value = isSpec(item?.datum) ? item.datum.value : undefined;
  if (!isValue(value)) return null;
  let g = item?.mark?.group;
  while (g && g.mark?.role !== "legend") g = g.mark?.group;
  if (!g?.mark || !isSpec(g.datum) || !isSpec(g.datum.scales)) return null;
  const scope = pathOf(g.mark) ?? "";
  const scale = scaleOf(g.datum.scales, spec, scope);
  return scale ? { scale, scope, value } : null;
};

/**
 * The toggles after a click on a legend's entry, each legend's values those its scale has now
 * besides those it had.
 *
 * @param toggles - the toggles before it
 * @param hit - the entry clicked
 * @param alone - a plain click, else a ctrl- or cmd-click
 * @param found - the chart's legends
 * @param domain - a scale's domain in the chart drawn
 * @returns the toggles after it
 */
export const clicked = (
  toggles: Toggles,
  hit: Hit,
  alone: boolean,
  found: Found[],
  domain: (scale: string) => unknown[]
): Toggles => {
  const out: Record<string, Toggle> = {};
  for (const { scale, scope } of found) {
    const was = toggles[scale];
    const values = [...(was?.values ?? [])];
    for (const v of domain(scale)) if (isValue(v) && !values.includes(v)) values.push(v);
    const hidden = was?.hidden ?? [];
    out[scale] = {
      scope,
      values,
      hidden: scale === hit.scale ? toggled(values, hidden, hit.value, alone) : hidden,
    };
  }
  return out;
};
