// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Modifiers' style sheets come from strangers. They may only style the
// modifier's own elements and what stands right beside them, and load nothing
// but their own assets, so whatever isn't known to be harmless is refused. The
// crate strims-emote's css.rs does the same; tests/data/sheets.json there holds
// both to it.

import * as csstree from "css-tree";

const isLoader = (name: string) => /^(url|src|image|(-webkit-)?image-set)$/.test(name);

interface Token {
  type: string;
  text: string;
}

const tokenize = (css: string): Token[] => {
  const tokens: Token[] = [];
  csstree.tokenize(css, (type, start, end) => {
    tokens.push({ type: csstree.tokenNames[type], text: css.substring(start, end) });
  });
  return tokens;
};

const closers: { [key: string]: string } = { "(": ")", "[": "]", "{": "}" };

const maxDepth = 16;

// Names have no escapes, which other code could read differently, and brackets
// close what they should and don't nest too deeply to be read.
const hasPlainTokens = (css: string): boolean => {
  const open: string[] = [];
  return tokenize(css).every(({ type, text }) => {
    switch (type) {
      case "string-token":
      case "comment-token":
        return true;
      case "bad-string-token":
      case "bad-url-token":
      case "CDO-token":
      case "CDC-token":
        return false;
    }
    if (text.includes("\\")) {
      return false;
    }
    const last = type === "url-token" ? "" : text.charAt(text.length - 1);
    if (last in closers) {
      return open.push(closers[last]) <= maxDepth;
    }
    if (last === ")" || last === "]" || last === "}") {
      return open.pop() === last;
    }
    return true;
  });
};

// Whether text css-tree didn't parse holds nothing that needs checking.
const isHarmless = (raw: csstree.Raw): boolean =>
  tokenize(raw.value).every(({ type, text }) => {
    switch (type) {
      case "url-token":
      case "at-keyword-token":
      case "{-token":
      case "}-token":
        return false;
      case "function-token":
        return !isLoader(text.slice(0, -1).toLowerCase());
      default:
        return true;
    }
  });

interface Compound {
  // What joins it to the one before.
  joint: string;
  nodes: csstree.CssNode[];
}

const compounds = (selector: csstree.Selector, relative: boolean): Compound[] | null => {
  const out: Compound[] = [];
  let joint = "";
  let nodes: csstree.CssNode[] = [];
  for (const node of selector.children.toArray()) {
    if (node.type !== "Combinator") {
      nodes.push(node);
      continue;
    }
    if (nodes.length !== 0) {
      out.push({ joint, nodes });
    } else if (!relative || out.length !== 0 || joint !== "") {
      return null;
    }
    joint = node.name;
    nodes = [];
  }
  return nodes.length === 0 ? null : [...out, { joint, nodes }];
};

const isThis = (node?: csstree.CssNode) => node?.type === "ClassSelector" && node.name === "this";

// The selectors given to a pseudo-class.
const selectorArgs = (node: csstree.PseudoClassSelector): csstree.Selector[] =>
  (node.children?.toArray() ?? []).flatMap((child) =>
    child.type === "SelectorList" ? (child.children.toArray() as csstree.Selector[]) : []
  );

const isPseudoClassAllowed = (node: csstree.PseudoClassSelector): boolean => {
  if (node.children === null) {
    return true;
  }
  const name = node.name.toLowerCase();
  if (/^nth-(last-)?(child|of-type)$/.test(name)) {
    const nth = node.children.first;
    return nth?.type === "Nth" && !nth.selector;
  }
  const args = selectorArgs(node);
  if (args.length === 0) {
    return false;
  }
  switch (name) {
    case "not":
      return args.every((arg) => isAllowed(arg, false));
    case "has":
      return args.every((arg) => isAllowed(arg, true));
    case "is":
    case "where":
      return args.every((arg) => isThis(arg.children.first) && isAllowed(arg, false));
    default:
      return false;
  }
};

const isAllowed = (selector: csstree.Selector, relative: boolean): boolean =>
  selector.type === "Selector" &&
  !!compounds(selector, relative)?.every(
    ({ joint, nodes }) =>
      ["", " ", ">", "+"].includes(joint) &&
      nodes.every((node, i) => {
        switch (node.type) {
          case "TypeSelector":
            return i === 0 && !node.name.includes("|");
          case "ClassSelector":
          case "IdSelector":
          case "AttributeSelector":
            return true;
          case "PseudoClassSelector":
            return isPseudoClassAllowed(node);
          case "PseudoElementSelector":
            return node.children === null;
          default:
            return false;
        }
      })
  );

const isBeforeThis = ({ children }: csstree.Selector) => {
  const [first, second] = children.toArray();
  return first?.type === "Combinator" && first.name === "+" && isThis(second);
};

const isRightBeforeThis = (node: csstree.CssNode) => {
  if (node.type !== "PseudoClassSelector" || node.name.toLowerCase() !== "has") {
    return false;
  }
  const args = selectorArgs(node);
  return args.length !== 0 && args.every(isBeforeThis);
};

// Whether it only selects where a `.this` is: on, in or right after one, or
// right before one.
const isTied = (selector: csstree.Selector): boolean => {
  const parts = compounds(selector, false) ?? [];
  return parts.some(({ nodes }, i) => {
    let steps = 0;
    while (parts[i + 1 + steps]?.joint === "+") {
      steps++;
    }
    return (
      (i === 0 && isThis(nodes[0]) && steps <= 1) || (nodes.some(isRightBeforeThis) && steps <= 2)
    );
  });
};

// Makes a selector find only the elements of modifier `name` in the element
// with id `scope`, and those beside them. False for one that could find more.
const sanitizeSelector = (selector: csstree.CssNode, scope: string, name: string): boolean => {
  if (selector.type !== "Selector" || !isAllowed(selector, false) || !isTied(selector)) {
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

const isPercentage = (selector: csstree.CssNode) =>
  selector.type === "Selector" &&
  selector.children.size === 1 &&
  selector.children.first.type === "Percentage";

const sanitizeUrl = (node: csstree.Url | csstree.StringNode, uris: Map<string, string>) => {
  const uri = uris.get(node.value);
  if (uri === undefined) {
    return false;
  }
  node.value = uri;
  return true;
};

const sanitizeFunction = (node: csstree.FunctionNode, uris: Map<string, string>): boolean => {
  const name = node.name.toLowerCase();
  if (!name.endsWith("image-set")) {
    return !isLoader(name);
  }
  // A string is a URL here, so none may come from a variable.
  const args = node.children.toArray();
  return (
    args.some(({ type }) => type === "Url" || type === "String") &&
    args.every((arg) => {
      switch (arg.type) {
        case "String":
          return sanitizeUrl(arg, uris);
        case "Url":
        case "Dimension":
        case "Operator":
          return true;
        default:
          return false;
      }
    })
  );
};

const isVariable = ({ property }: csstree.Declaration) => property.startsWith("--");

const sanitizeDeclaration = (node: csstree.CssNode, uris: Map<string, string>): boolean => {
  if (node.type !== "Declaration" || !/^[-\w\u0080-\uffff]+$/.test(node.property)) {
    return false;
  }
  if (!isVariable(node)) {
    node.property = node.property.toLowerCase();
  }
  if (node.property === "position") {
    const words = node.value.type === "Value" ? node.value.children.toArray() : [];
    const [word] = words;
    if (
      words.length !== 1 ||
      word.type !== "Identifier" ||
      !/^(relative|absolute)$/i.test(word.name)
    ) {
      return false;
    }
  }

  let ok = true;
  csstree.walk(node.value, (value) => {
    switch (value.type) {
      case "Raw":
        ok &&= isHarmless(value);
        break;
      case "Url":
        ok &&= sanitizeUrl(value, uris);
        break;
      case "Function":
        ok &&= sanitizeFunction(value, uris);
        break;
    }
  });
  return ok;
};

// Names the sheet's keyframes and the animations that use them after the sheet.
const renameAnimations = (ast: csstree.CssNode, prefix: string) => {
  const names = new Set<string>();
  const variables = new Map<string, csstree.Declaration[]>();
  const values: csstree.CssNode[] = [];
  csstree.walk(ast, (node) => {
    if (node.type === "Atrule" && node.name !== "media") {
      const name = (node.prelude as csstree.AtrulePrelude).children.first;
      if (name.type === "Identifier") {
        names.add(name.name);
        name.name = prefix + name.name;
      } else if (name.type === "String") {
        names.add(name.value);
        name.value = prefix + name.value;
      }
    } else if (node.type === "Declaration") {
      if (/^(-webkit-)?animation(-name)?$/.test(node.property)) {
        values.push(node.value);
      } else if (isVariable(node)) {
        if (!variables.has(node.property)) {
          variables.set(node.property, []);
        }
        variables.get(node.property).push(node);
      }
    }
  });

  // Variables animations are made of have names in them too.
  for (let i = 0; i < values.length; i++) {
    const keys = new Set<csstree.CssNode>();
    csstree.walk(values[i], (node) => {
      if (node.type === "Function" && node.name.toLowerCase() === "var") {
        const key = node.children.first;
        if (key?.type === "Identifier") {
          keys.add(key);
          for (const { value } of variables.get(key.name) ?? []) {
            values.push(value);
          }
          variables.delete(key.name);
        }
      } else if (node.type === "Identifier" && !keys.has(node) && names.has(node.name)) {
        node.name = prefix + node.name;
      } else if (node.type === "String" && names.has(node.value)) {
        node.value = prefix + node.value;
      }
    });
  }
};

// The rules of modifier `name`'s style sheet, for the element with id `scope`,
// or none if it could reach further. `uris` has its assets by name.
export const sanitizeStyleSheet = (
  css: string,
  scope: string,
  name: string,
  uris: Map<string, string>
): string[] => {
  if (!hasPlainTokens(css)) {
    return [];
  }
  const ast = csstree.parse(css, { parseCustomProperty: true }) as csstree.StyleSheet;

  const without = (list: csstree.List<csstree.CssNode>) =>
    list.toArray().filter(({ type }) => type !== "Comment");

  const sanitizeRule = (
    node: csstree.CssNode,
    sanitize: (selector: csstree.CssNode) => boolean
  ): boolean =>
    node.type === "Rule" &&
    node.prelude.type === "SelectorList" &&
    node.prelude.children.size !== 0 &&
    node.prelude.children.toArray().every(sanitize) &&
    without(node.block.children)
      .filter((child) => !(child.type === "Raw" && child.value === ";"))
      .every((child) => sanitizeDeclaration(child, uris));

  const sanitizeNode = (node: csstree.CssNode): boolean => {
    if (node.type !== "Atrule") {
      return sanitizeRule(node, (selector) => sanitizeSelector(selector, scope, name));
    }
    if (!node.block || node.prelude?.type === "Raw") {
      return false;
    }
    const children = without(node.block.children);
    node.name = node.name.toLowerCase();
    switch (node.name) {
      case "media": {
        let ok = children.every(sanitizeNode);
        if (node.prelude) {
          csstree.walk(node.prelude, ({ type }) => {
            ok &&= type !== "Raw" && type !== "Url" && type !== "Function";
          });
        }
        return ok;
      }
      case "keyframes":
      case "-webkit-keyframes": {
        const { size, first } = node.prelude?.children ?? {};
        return (
          size === 1 &&
          (first.type === "Identifier" || first.type === "String") &&
          children.every((child) => sanitizeRule(child, isPercentage))
        );
      }
      default:
        return false;
    }
  };

  const nodes = without(ast.children).filter(
    (node) => !(node.type === "Atrule" && node.name.toLowerCase() === "charset" && !node.block)
  );
  if (!nodes.every(sanitizeNode)) {
    return [];
  }
  ast.children = new csstree.List<csstree.CssNode>().fromArray(nodes);
  renameAnimations(ast, `anim_${scope}_${name}--`);
  return nodes.map((node) => csstree.generate(node));
};
