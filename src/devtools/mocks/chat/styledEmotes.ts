// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import * as chatv1 from "../../../apis/strims/chat/v1/chat.pb";
import { Image, ImageType } from "../../../apis/strims/type/image.pb";
import { imageBytes } from "../images";
import assetBundle, { modifiers } from "./assetBundle";
import imgGigachad from "./emotes/styled/Gigachad.png";
import imgHocusPocus from "./emotes/styled/HocusPocus.png";
import imgMiyanoHype from "./emotes/styled/MiyanoHype.png";
import imgOHTTER from "./emotes/styled/OHTTER.png";
import imgPepoCopter from "./emotes/styled/PepoCopter.png";
import imgPepoTurkey from "./emotes/styled/PepoTurkey.png";
import imgTIMID from "./emotes/styled/TIMID.png";
import imgBat from "./emotes/styled/bat.png";
import imgFireball from "./emotes/styled/fireball.png";
import imgPsistormMask from "./emotes/styled/psistorm-mask.png";
import imgPsistorm from "./emotes/styled/psistorm.png";

// chat-gui's emotes with styles of their own (assets/anim*.scss; some have
// theirs in one season only) as emotes with CustomCSS.

const { EMOTE_SCALE_2X: X2, EMOTE_SCALE_4X: X4 } = chatv1.EmoteScale;

type Frames = [at: number, style: string][];

const keyframes = (name: string, frames: Frames) =>
  `@keyframes ${name} {
${frames.map(([at, style]) => `  ${+at.toFixed(4)}% { ${style} }`).join("\n")}
}`;

const asset = (name: string, src: string, width: number, height: number) =>
  new chatv1.StyleSheet_Asset({
    name,
    image: new Image({ type: ImageType.IMAGE_TYPE_PNG, width, height, data: imageBytes(src) }),
  });

// A repeatable stand-in for Sass's random(n): 1 to n.
const random = (() => {
  let seed = 1;
  return (n: number) => ((seed = (seed * 48271) % 2147483647) % n) + 1;
})();

// An animation of the whole emote that hovering makes endless.
const animated = (animation: string, frames: Frames, style = "", canAnimateForever = false) => `
.this { ${style} animation: own ${animation}; }
.this:hover${canAnimateForever ? ", .this.chat__emote_container--animate_forever" : ""} {
  animation-iteration-count: infinite;
}
${keyframes("own", frames)}`;

const nudge: Frames = [
  [0, "transform: translateX(0);"],
  [100, "transform: translateX(3px);"],
];

const laugh: Frames = [
  [0, "transform: translate(0px, 0px);"],
  [50, "transform: translate(0px, 3px);"],
  [100, "transform: translate(0px, 0px);"],
];

const mirror = ".chat__emote_container--mirror";
const emotes = [".chat__emote_container--root", ".chat__emote--root"];

// The emote after this one, or before it if this one is mirrored...
const facingRight = [
  (e: string) => `.this:not(:has(${mirror})) + ${e}`,
  (e: string) => `${e}:has(+ .this ${mirror})`,
];
// ...and the other way round.
const facingLeft = [
  (e: string) => `${e}:has(+ .this):not(:has(+ .this ${mirror}))`,
  (e: string) => `.this:has(${mirror}) + ${e}`,
];

const target = (facing: typeof facingRight, ...parts: string[]) =>
  (parts.length ? parts : [""])
    .flatMap((part) => facing.flatMap((select) => emotes.map((e) => select(e) + part)))
    .join(", ");

const targetForever = (facing: typeof facingRight, part = "") =>
  facing
    .flatMap((select) => [
      ...emotes.map((e) => `${select(e)}:hover${part}`),
      ...emotes.map((e) => select(e + e.replace("--root", "--animate_forever")) + part),
    ])
    .join(", ");

// An emote's own box cuts off what's drawn around it, unless it's told not to.
// A sprite's has to, so around one with no modifiers nothing shows.
const exposed = (facing: typeof facingRight) =>
  `${facing.map((select) => select(".chat__emote--root")).join(", ")} { overflow: visible; }`;

const range = (n: number) => Array.from({ length: n }, (_, i) => i);

const gigachad = () => {
  const throws = (scale: number) =>
    range(8)
      .map(
        (i) =>
          `--offset-x-${i}: ${random(60) + 20}%; --offset-y-${i}: ${random(40) + 20}%; ` +
          `--scale-${i}: ${random(scale) + 100}%;`
      )
      .join(" ");
  return `
${exposed(facingRight)}
${target(facingRight)} {
  animation: shake 6s 375ms linear; transform-origin: 50% 100%;
}
${target(facingRight, "::before", "::after")} {
  content: ""; pointer-events: none; position: absolute; top: 50%; left: 50%; margin: -8px -6px;
  width: 16px; height: 12px;
  background-image: url("fireball.png"); background-size: 240px 12px;
  background-position: 16px 0px; background-repeat: no-repeat;
  animation: fireball 750ms 8 step-start, fly 6s linear; animation-fill-mode: none, forwards;
  z-index: 2;
}
${target(facingRight, "::before")} { ${throws(50)} animation-delay: 0.5s; }
${target(facingRight, "::after")} { ${throws(100)} }
${[
  targetForever(facingRight),
  targetForever(facingRight, "::before"),
  targetForever(facingRight, "::after"),
].join(", ")} { animation-iteration-count: infinite; }
${keyframes(
  "shake",
  range(16).flatMap((i): Frames => [
    [(100 / 16) * i, "transform: scaleY(1); filter: brightness(1);"],
    [(100 / 16) * (i + 2 / 15), "transform: scaleY(1); filter: brightness(1.3);"],
    [(100 / 16) * (i + 6 / 15), `transform: scaleY(${random(30) + 60}%); filter: brightness(1.2);`],
    [(100 / 16) * (i + 1) - 1, "transform: scaleY(1); filter: brightness(1);"],
  ])
)}
${keyframes("fireball", [
  ...range(15).map((i): Frames[0] => [(100 / 15) * i, `background-position-x: ${-16 * i}px;`]),
  [100, "background-position-x: 240px;"],
])}
${keyframes(
  "fly",
  range(8).flatMap((i): Frames => {
    const turned = (y: string) =>
      `transform: translateY(${y}) rotate(90deg) scale(var(--scale-${i}));`;
    const place = `left: var(--offset-x-${i}); top: var(--offset-y-${i});`;
    return [
      [12.5 * i, `${turned("-30px")} ${place}`],
      [12.5 * (i + 7 / 15), turned("0")],
      [12.5 * (i + 1) - 1, `${turned("0")} ${place}`],
    ];
  })
)}`;
};

const psistorm = () => {
  const shake = () => {
    const px = () => `${random(20) / 10}px`;
    return `transform: translate3d(${px()}, ${px()}, ${px()});`;
  };
  const flicker = () =>
    `transform: translate3d(${random(3)}px, ${random(3)}px, ${random(3)}px) ` +
    `scale(${(102 - random(4)) / 100});`;
  return `
${exposed(facingRight)}
${target(facingRight)} {
  margin-right: 0; margin-left: 0; animation: flicker 2s 3;
}
${target(facingRight, "::before", "::after")} {
  content: ""; pointer-events: none; position: absolute; top: 50%; left: 50%; margin: -20px -28px;
  width: 64px; height: 48px;
}
${target(facingRight, "::before")} {
  opacity: 0.8; mix-blend-mode: screen; background-color: #00a;
  mask-image: url("psistorm-mask.png"); mask-size: 896px 48px; mask-position: 64px 0px;
  mask-repeat: no-repeat;
  animation: storm-mask 2s 3; animation-timing-function: step-start; z-index: 2;
}
${target(facingRight, "::after")} {
  background-image: url("psistorm.png"); background-size: 896px 48px; background-position-x: 64px;
  background-repeat: no-repeat; filter: brightness(120%);
  animation: storm 2s 3; animation-timing-function: step-start; z-index: 3;
}
${[
  targetForever(facingRight),
  targetForever(facingRight, "::before"),
  targetForever(facingRight, "::after"),
].join(", ")} { animation-iteration-count: infinite; }
${keyframes("flicker", [
  ...range(28).map((i): Frames[0] => [
    (100 / 28) * i,
    `${flicker()} filter: brightness(${140 - random(80)}%);`,
  ]),
  [100, `${flicker()} filter: brightness(1);`],
])}
${keyframes("storm", [
  ...range(14).map((i): Frames[0] => [(100 / 14) * i, `background-position-x: ${-64 * i}px;`]),
  [100, "background-position-x: 0px;"],
])}
${keyframes("storm-mask", [
  ...range(14).map((i): Frames[0] => [
    (100 / 14) * i,
    `${shake()} mask-position: ${-64 * i}px 0px;`,
  ]),
  [100, `${shake()} mask-position: 0px 0px;`],
])}`;
};

const glow = (px: number, alpha: number) =>
  `box-shadow: 0 0 ${px}px ${px}px rgba(208, 116, 251, ${alpha});`;

const miyanoHype = `
${exposed(facingLeft)}
${target(facingLeft)} {
  margin-right: 0; margin-left: 0; animation: yump 800ms 3; animation-delay: .3s;
}
${target(facingLeft, "::after")} {
  content: ""; position: absolute; border-radius: 50%; top: 32px; left: 0; width: 100%;
  height: 100%;
  clip-path: polygon(0 -60px, 100% -60px, 100% calc(-32px + 100%), 0 calc(-32px + 100%));
  animation: glow 800ms 3; z-index: 1;
}
${targetForever(facingLeft, "::after")} { animation: glow-on 1s infinite; }
${keyframes("glow", [
  [40, glow(0, 0.7)],
  [50, glow(20, 0.7)],
  [100, glow(0, 0.7)],
])}
${keyframes("glow-on", [
  [0, glow(8, 0.4)],
  [40, glow(20, 0.7)],
  [100, glow(8, 0.4)],
])}
${keyframes("yump", [
  [0, "transform: translate(0px, 0px);"],
  [25, "transform: translate(0px, -7.5px) rotate(-3deg); animation-timing-function: ease;"],
  [37, "transform: translate(0px, 0px) rotate(-3deg); animation-timing-function: ease-in;"],
  [55, "transform: translate(0px, -3px) rotate(4deg); animation-timing-function: ease;"],
  [60, "transform: translate(0px, 0px) rotate(4deg); animation-timing-function: ease-in;"],
  [75, "transform: translate(0px, -1.5px); animation-timing-function: ease;"],
  [100, "transform: translate(0px, 0px); animation-timing-function: ease-in;"],
])}`;

const last = "transform: translateX(calc(var(--width) - var(--animation-spritesheet-width)));";

// A dozen frames' time on the first and the last of its 33.
const hocusPocus = `
.this { animation: vanish 4750ms ease-out 1; }
.this .chat__emote { animation: held 2375ms steps(32) 3 none alternate; ${last} }
.this:hover, .this:hover .chat__emote, .this.chat__emote_container--animate_forever,
.this .chat__emote--animate_forever { animation-iteration-count: infinite; }
${keyframes("held", [
  [0, "transform: translateX(0);"],
  [(100 / 57) * 12, "transform: translateX(0);"],
  [100 - (100 / 57) * 12, last],
  [100, last],
])}
${keyframes("vanish", [
  [0, "filter: none;"],
  [73, "filter: brightness(1) invert(0);"],
  [100, "filter: brightness(0) invert(1);"],
])}`;

// It hides behind the name of who it follows, and keeps still elsewhere.
const timid = `
.this .chat__emote {
  background-position-y: center; animation: frames 1s steps(12) 1, duck 6s ease 500ms 1;
}
.this:not(.chat__message__author + .this) .chat__emote { transform: none; animation-name: none, duck; }
${keyframes("frames", [
  [0, "transform: translateX(0);"],
  [100, "transform: translateX(calc(-1 * var(--animation-spritesheet-width)));"],
])}
${keyframes("duck", [
  [0, "background-position-y: 0px;"],
  [10, "background-position-y: 20px;"],
])}`;

const wing = (flip: number, folded: number, spread: number): Frames => [
  [0, "opacity: 1;"],
  [20, `transform: scaleX(${flip * folded}) rotate(50deg); opacity: 1;`],
  [50, `transform: scaleX(${flip});`],
  [90, `transform: scaleX(${flip * spread}) rotate(-30deg); opacity: 1;`],
  [100, "opacity: 1;"],
];

// chat-gui's Halloween turns some emotes into bats (assets/chat/css/spooky.css).
const bat = new chatv1.Modifier({
  id: BigInt(3100),
  name: "bat",
  styleSheet: {
    css: `
.this { animation: bounce 0.4s ease-in-out 10, away 4s ease 1 !important; }
.this::before, .this::after {
  content: ""; position: absolute; width: 100%; height: 100%; bottom: -10%;
  background: url("bat.png"); background-repeat: no-repeat; z-index: 2;
  animation-iteration-count: 20; animation-timing-function: ease; animation-duration: 0.4s;
  animation-delay: 0.05s; transform-origin: 0% 70%; transform: rotate(20deg); opacity: 0;
}
.this::before { right: -95%; animation-name: wing-r; }
.this::after { right: 0; animation-name: wing-l; transform: scaleX(-1) rotate(20deg); }
${keyframes("wing-r", wing(1, 0.6, 0.5))}
${keyframes("wing-l", wing(-1, 0.6, 0.5))}
${keyframes("away", [
  [0, "overflow: unset;"],
  [25, "transform: translate(120px, -20px);"],
  [60, "transform: translate(30px, -100px);"],
  [100, "overflow: unset;"],
])}
${keyframes("bounce", [
  [0, "top: 0px;"],
  [20, "top: -5px;"],
  [90, "top: 10px;"],
])}`,
    assets: [asset("bat.png", imgBat, 32, 32)],
  },
});

// Styles for emotes the room already has.
const styles: Record<string, string> = {
  OverRustle: animated("100ms 7", nudge),
  ITSRAWWW: animated("100ms 7", nudge),
  MLADY: animated(
    "250ms 3",
    [
      [0, "transform: rotate(0deg);"],
      [30, "transform: rotate(20deg);"],
      [80, "transform: rotate(-10deg);"],
      [100, "transform: rotate(0deg);"],
    ],
    "transform-origin: 4px bottom;"
  ),
  SpookerZ: animated("250ms 3", [
    [25, "transform: translate(0px, 4px);"],
    [75, "transform: rotate(-10deg);"],
    [100, "transform: rotate(0deg); transform-origin: 4px bottom;"],
  ]),
  DANKMEMES: animated("1s 2", [
    [0, "filter: hue-rotate(0deg);"],
    [50, "filter: hue-rotate(360deg);"],
    [100, "filter: hue-rotate(0deg);"],
  ]),
  WEEWOO: animated("1.5s 1", [
    [0, "opacity: 1;"],
    [10, "opacity: 0.5; filter: hue-rotate(0deg);"],
    [11, "filter: hue-rotate(170deg);"],
    [35, "opacity: 1;"],
    [50, "opacity: 0.2; filter: hue-rotate(170deg);"],
    [51, "filter: hue-rotate(310deg);"],
    [65, "opacity: 1;"],
    [90, "opacity: 0.2; filter: hue-rotate(310deg);"],
    [91, "filter: hue-rotate(0deg);"],
    [100, "opacity: 1;"],
  ]),
  Hhhehhehe: animated(
    "500ms 1",
    range(6).map((i) => [
      i * 20,
      `transform: translate(0px, ${(i % 2) * 3}px) rotate(${(i % 2) * -6}deg);`,
    ])
  ),
  DJPepo: animated(
    "500ms 7",
    [
      [0, "transform: translateY(0);"],
      [100, "transform: translateY(2px);"],
    ],
    "",
    true
  ),
  PepeLaugh: animated("200ms 5", laugh, "", true),
  NeneLaugh: animated("200ms 5", laugh, "", true),
  NOBULLY: ".this:hover { filter: invert(100%); }",
  REE: animated("100ms 64", nudge, "", true),
  DOIT: psistorm(),
};

const styleAssets: Record<string, chatv1.StyleSheet_Asset[]> = {
  DOIT: [
    asset("psistorm.png", imgPsistorm, 1792, 96),
    asset("psistorm-mask.png", imgPsistormMask, 1792, 96),
  ],
  Gigachad: [asset("fireball.png", imgFireball, 960, 48)],
};

interface Sheet {
  src: string;
  width: number;
  height: number;
  scale?: chatv1.EmoteScale;
  css: string;
  sprite?: chatv1.EmoteEffect_ISpriteAnimation;
}

const hop = (y: number, x: string, turn: number) =>
  `transform: translateY(${y}px) ${x} rotate(${turn}deg);`;
const turkeyHops = [
  ["X(1px)", "X(4px)", 7, 12],
  ["Z(1px)", "Z(4px)", 7, 25],
  ["X(-1px)", "X(-4px)", -7, -12],
  ["Z(-1px)", "Z(-4px)", -7, -25],
] as const;

// Emotes the room lacks.
const sheets: Record<string, Sheet> = {
  PepoTurkey: {
    src: imgPepoTurkey,
    width: 156,
    height: 128,
    css: animated(
      "1.4s 4",
      [
        ...turkeyHops.flatMap(([near, far, turn, most], i): Frames => [
          [25 * i, "transform: translateY(0px);"],
          [25 * i + 6.25, hop(-3, `translate${near}`, turn)],
          [25 * i + 12.5, hop(-5, `translate${far}`, most)],
          [25 * i + 18.75, hop(-3, `translate${near}`, turn)],
        ]),
        [100, "transform: translateY(0px);"],
      ],
      "transform-origin: bottom center;"
    ),
  },
  PepoCopter: {
    src: imgPepoCopter,
    width: 9120,
    height: 128,
    css: animated(
      "500ms ease-in-out 16 alternate",
      [
        [0, "transform: translateY(0);"],
        [100, "transform: translateY(3px);"],
      ],
      "",
      true
    ),
    sprite: { frameCount: 30, durationMs: 1000, iterationCount: 8 },
  },
  OHTTER: {
    src: imgOHTTER,
    width: 2772,
    height: 64,
    scale: X2,
    css: animated(
      "1.4s ease-out 1 alternate",
      [
        [0, "transform: scale(1) translate(0, 0); clip-path: inset(0);"],
        [30, "transform: scale(1.2) translate(-5%, 10%); clip-path: inset(0 5% 20% 15%);"],
        [100, "transform: scale(1.2) translate(-5%, 10%); clip-path: inset(0 5% 20% 15%);"],
      ],
      "transform: scale(1.2) translate(-5%, 10%); clip-path: inset(0 5% 20% 15%);",
      true
    ),
    sprite: {
      frameCount: 42,
      durationMs: 1400,
      iterationCount: 1,
      endOnFrame: 42,
      alternateDirection: true,
    },
  },
  HocusPocus: {
    src: imgHocusPocus,
    width: 5016,
    height: 128,
    css: hocusPocus,
    sprite: { frameCount: 33, durationMs: 1375, iterationCount: 3, alternateDirection: true },
  },
  TIMID: {
    src: imgTIMID,
    width: 1536,
    height: 128,
    css: timid,
    sprite: { frameCount: 12, durationMs: 1000, iterationCount: 1, endOnFrame: 12 },
  },
  Gigachad: {
    src: imgGigachad,
    width: 6240,
    height: 64,
    scale: X2,
    css: gigachad(),
    sprite: { frameCount: 60, durationMs: 2000, iterationCount: 2, alternateDirection: true },
  },
  MiyanoHype: {
    src: imgMiyanoHype,
    width: 1280,
    height: 128,
    css: miyanoHype,
    sprite: { frameCount: 10, durationMs: 800, iterationCount: 3 },
  },
};

const customCss = (name: string, css: string) =>
  new chatv1.EmoteEffect({
    effect: { customCss: { styleSheet: { css, assets: styleAssets[name] ?? [] } } },
  });

// The room's asset bundle with these emotes, and bats, in it.
const styledBundle = async (): Promise<chatv1.AssetBundle> => {
  const bundle = await assetBundle();
  const others = bundle.emotes.filter(({ name }) => !(name in sheets));
  return new chatv1.AssetBundle({
    ...bundle,
    emotes: [
      ...others.map((emote) =>
        emote.name in styles
          ? new chatv1.Emote({
              ...emote,
              effects: [
                customCss(emote.name, styles[emote.name]),
                ...emote.effects.filter(({ effect }) => effect.case === animation),
              ],
            })
          : emote
      ),
      ...Object.entries(sheets).map(
        ([name, { src, width, height, scale = X4, css, sprite }], i) =>
          new chatv1.Emote({
            id: BigInt(3200 + i),
            name,
            images: [
              {
                data: imageBytes(src),
                fileType: chatv1.EmoteFileType.FILE_TYPE_PNG,
                width,
                height,
                scale,
              },
            ],
            effects: [
              customCss(name, css),
              ...(sprite ? [new chatv1.EmoteEffect({ effect: { spriteAnimation: sprite } })] : []),
            ],
          })
      ),
    ],
    modifiers: [...modifiers, bat],
  });
};

const animation = chatv1.EmoteEffect_EffectCase.SPRITE_ANIMATION;

// What to show of them, as "emote:modifier emote": those with a space are
// beside each other, and @author is a message's author.
export const styledCells = [
  ...["OverRustle", "MLADY", "SpookerZ", "DANKMEMES", "WEEWOO", "Hhhehhehe", "ITSRAWWW", "DJPepo"],
  ...["PepeLaugh", "NeneLaugh", "PepoTurkey", "NOBULLY", "REE", "PepoCopter", "OHTTER"],
  ...[
    "HocusPocus",
    "FeelsGoodMan:bat",
    "TIMID",
    "@author TIMID",
    "MLADY:mirror",
    "OverRustle:spin",
  ],
  ...["OHTTER:gold", "Gigachad FeelsGoodMan", "Gigachad PeepoRun:wide", "FeelsGoodMan Gigachad"],
  ...["FeelsGoodMan:wide Gigachad:mirror", "Gigachad:mirror FeelsGoodMan", "Gigachad Gigachad"],
  ...[
    "DOIT FeelsGoodMan:mirror",
    "FeelsGoodMan DOIT:mirror",
    "DOIT:mirror PeepoRun",
    "DOIT PeepoRun",
    "FeelsGoodMan MiyanoHype",
  ],
  ...["PeepoRun:mirror MiyanoHype", "MiyanoHype:mirror FeelsGoodMan", "MiyanoHype FeelsGoodMan"],
];

export default styledBundle;
