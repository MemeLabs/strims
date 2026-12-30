// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import * as csstree from "css-tree";

const isSelector = (node: csstree.CssNode): node is csstree.Selector => node.type === "Selector";

/** The selectors given to a pseudo-class. */
const selectorArgs = (node: csstree.PseudoClassSelector): csstree.Selector[] =>
  (node.children?.toArray() ?? []).flatMap((child) => {
    const list = child.type === "Nth" ? child.selector : child;
    return list?.type === "SelectorList" ? list.children.toArray().filter(isSelector) : [];
  });

const isThis = (node?: csstree.CssNode) => node?.type === "ClassSelector" && node.name === "this";

const isAllowed = (selector: csstree.Selector): boolean =>
  selector.children.toArray().every((node) => {
    switch (node.type) {
      case "Combinator":
        return node.name !== "~";
      case "PseudoClassSelector": {
        const args = selectorArgs(node);
        const anyClass = node.name === "not" || node.name === "has";
        return args.every((arg) => (anyClass || isThis(arg.children.first)) && isAllowed(arg));
      }
      default:
        return true;
    }
  });

const isBeforeThis = ({ children }: csstree.Selector) => {
  const [first, second] = children.toArray();
  return first?.type === "Combinator" && first.name === "+" && isThis(second);
};

/** Whether it only selects where a `.this` is: on, in or right after one, or right before one. */
const isTied = ({ children }: csstree.Selector): boolean =>
  isThis(children.first) ||
  children.toArray().some((node) => {
    if (node.type !== "PseudoClassSelector" || node.name !== "has") {
      return false;
    }
    const args = selectorArgs(node);
    return args.length !== 0 && args.every(isBeforeThis);
  });

/**
 * Makes a modifier's selector find only the elements of modifier `name` in the
 * element with id `scope`, and those beside them. False for one that could find
 * more. The crate strims-emote's css.rs refuses the same.
 */
export const sanitizeSelector = (
  selector: csstree.Selector,
  scope: string,
  name: string
): boolean => {
  if (!isTied(selector) || !isAllowed(selector)) {
    return false;
  }

  csstree.walk(selector, (node) => {
    if (node.type === "ClassSelector" && node.name === "this") {
      node.name = `chat__emote_container--${name}`;
    }
  });
  selector.children.prependList(
    new csstree.List<csstree.CssNode>().fromArray([
      csstree.fromPlainObject({ type: "IdSelector", name: scope }),
      csstree.fromPlainObject({ type: "Combinator", name: " " }),
    ])
  );
  return true;
};
