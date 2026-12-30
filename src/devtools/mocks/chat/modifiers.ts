// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import imgAngel1x from "../../../../assets/chat/modifiers/angel-1x.png";
import imgAngel2x from "../../../../assets/chat/modifiers/angel-2x.png";
import imgAngel4x from "../../../../assets/chat/modifiers/angel-4x.png";
import imgBanned from "../../../../assets/chat/modifiers/banned.png";
import imgDank from "../../../../assets/chat/modifiers/dank.png";
import imgJam from "../../../../assets/chat/modifiers/jam.svg";
import imgNoise from "../../../../assets/chat/modifiers/noise.svg";
import imgRainStatic from "../../../../assets/chat/modifiers/rain-static.png";
import imgRain from "../../../../assets/chat/modifiers/rain.png";
import imgSnowStatic from "../../../../assets/chat/modifiers/snow-static.png";
import imgSnow from "../../../../assets/chat/modifiers/snow.png";
import imgVirus from "../../../../assets/chat/modifiers/virus.png";
import imgVirusLeft from "../../../../assets/chat/modifiers/virus_left.png";
import imgVirusMask from "../../../../assets/chat/modifiers/virus_mask.png";
import imgVirusMaskLeft from "../../../../assets/chat/modifiers/virus_mask_left.png";
import * as chatv1 from "../../../apis/strims/chat/v1/chat.pb";
import { Image, ImageType } from "../../../apis/strims/type/image.pb";
import { imageBytes } from "../images";

// chat-gui's modifiers (assets/chat/css/generify.scss) as style sheets.
//
// Rules of one specificity never set the same property: StyleSheet's order
// among them isn't the sheet's.
//
// chat-gui wraps an emote in a line box LINE px tall that ends where the
// emote does and is 2px wider on either side. The wrapper here is the
// emote's own box, so offsets are taken from its bottom edge.
const LINE = 22;

const { IMAGE_TYPE_APNG: APNG, IMAGE_TYPE_PNG: PNG, IMAGE_TYPE_SVG: SVG } = ImageType;

const asset = (name: string, type: ImageType, src: string, width: number, height: number) =>
  new chatv1.StyleSheet_Asset({
    name,
    image: new Image({ type, width, height, data: imageBytes(src) }),
  });

// Styles the box showing the emote's picture: itself, or a sprite's one frame
// (`reset` undoes `style` on the sprite sheet inside it).
const picture = (parent: string, style: string, reset: string) => `
${parent} .chat__emote, ${parent} .chat__emote_container--meme { ${style} }
${parent} .chat__emote.chat__emote--animated.chat__emote { ${reset} }`;

const emotes = (names: string[], suffix = "") =>
  names.map((n) => `.this.chat__emote_container--emote_${n}${suffix}`).join(", ");

const forever = (suffix = "") =>
  `.this:hover${suffix}, .this.chat__emote_container--animate_forever${suffix}`;

// Transforms turn about the middle of chat-gui's line box.
const origin = `transform-origin: 50% calc(var(--height) - ${LINE / 2}px);`;

// Room at an emote's sides, on top of the root's 3px.
const sides = (px: number) => `
.this { margin-left: ${px}px; margin-right: ${px}px; }
.this.chat__emote_container--root { margin-left: ${px + 3}px; margin-right: ${px + 3}px; }`;

const rustle = `
.this { animation: rustle 100ms 7; }
.this:hover { animation-iteration-count: infinite; }
@keyframes rustle {
  0% { transform: translateX(0); }
  100% { transform: translateX(3px); }
}`;

const weather = (name: string, bleed = 2) => `
.this::before, .this::after {
  content: ""; position: absolute; left: ${-bleed}px; right: ${-bleed}px; bottom: 0; height: 36px; z-index: 1;
  pointer-events: none;
  background-image: url("${name}-static.png");
  animation: ${name} 6s 1;
}
.this::after { background-position: 32px 32px; }
${forever("::before")}, ${forever("::after")} { animation-iteration-count: infinite; }
@keyframes ${name} {
  0% { background-image: url("${name}.png"); }
  100% { background-image: url("${name}.png"); }
}`;

// Two particles that rise through the emote, seen only over it.
const particles = (style: string) => `
.this { overflow: hidden; }
.this::before, .this::after {
  ${style}
  position: absolute; bottom: 10px; z-index: 2; visibility: hidden;
}
.this::before { left: -3px; animation: particle 0.8s -0.2s 6; }
.this::after { right: -7px; animation: particle 0.8s -0.4s 6; }
.this:hover::before, .this:hover::after { animation-iteration-count: infinite; }
@keyframes particle {
  0%, 2% { opacity: 0; }
  0% { visibility: visible; transform: scale(0); bottom: -30%; }
  50% { opacity: 1; transform: scale(0.6); }
  100% { transform: scale(0.6); bottom: 50%; opacity: 0; }
}`;

const emoji = (char: string) =>
  `content: "${char}"; color: #000; font-size: 18px; line-height: ${LINE}px;`;

// An emote crossing the box: `.this` clips, the extra wrap moves.
const crossing = (name: string, timing: string, frames: string) => {
  const mover = `.this .chat__emote_container--${name}__extra_1`;
  return `
${sides(-2)}
.this { padding: 0 2px; clip-path: polygon(0 -100%, 100% -100%, 100% 200%, 0 200%); }
${mover} { margin: 0 -2px; padding: 0 2px; animation: ${name} 6s ${timing} 1.5; }
.this:hover .chat__emote_container--${name}__extra_1,
${mover}.chat__emote_container--animate_forever { animation-iteration-count: infinite; }
@keyframes ${name} { ${frames} }`;
};

const crossingSpeed = (style: string) =>
  ["slide", "peek"]
    .map((n) => `.this .chat__emote_container.chat__emote_container--${n}__extra_1 { ${style} }`)
    .join("\n");

const wing = (side: string, d: number) => {
  const frame = (at: number, x: number, rz: number, ry: number, rx: number) =>
    `${at}% { transform: scaleX(${+(d * x).toFixed(3)}) translateZ(-100px) rotateZ(${rz}deg) rotateY(${ry}deg) rotateX(${rx}deg); }`;
  return `@keyframes wing-${side} {
  ${frame(0, 0.9, 40, 50, 60)}
  ${frame(25, 1.1, 25, 35, 50)}
  ${frame(50, 0.85, -15, 20, -20)}
  ${frame(75, 0.6, 10, 10, 35)}
  ${frame(100, 0.9, 40, 50, 65)}
}`;
};

// chat-gui draws these at random in each build.
const jitter = () => {
  let seed = 1;
  const next = () => 100 - ((seed = (seed * 48271) % 2147483647) % 200);
  return Array.from(
    { length: 71 },
    (_, i) => `${+((i + 1) * 1.3889).toFixed(4)}% { mask-position: ${next()}px ${next()}px; }`
  ).join("\n  ");
};

const lagFrames = [0, 12, 25, 37, 50, 62, 75, 87, 100]
  .map(
    (at, i) =>
      `${at}% { mask-image: linear-gradient(to top, transparent ${100 - i * 12.5}%, black 0%); }`
  )
  .join("\n  ");

// The sprites' playback, which `.this .chat__emote` outranks in Emote.scss.
const playback = (style: string) => `.this .chat__emote--animated { ${style} }`;
const playbackForever = `
.this .chat__emote--animated:hover, .this .chat__emote--animated.chat__emote--animate_forever {
  animation-iteration-count: infinite;
}`;

const facingLeft = [
  ...["4Head", "ASLAN", "AYAYA", "BabyRage", "billyWeird", "cmonBruh", "COGGERS", "ComfyMoobers"],
  ...["DAFUK", "DuckerZ", "FerretLOL", "GODMAN", "haHAA", "ITSRAWWW", "LUL", "MiyanoBird"],
  ...["MiyanoComfy", "MiyanoHype", "MiyanoSip", "MLADY", "NOM", "NotLikeThis", "OMEGALUL"],
  ...["PIKOHH", "POGGERS", "SHOCK", "SLEEPY", "SpookerZ", "SPY", "SUGOI", "UWOTM8"],
  ...["VroomVroom", "WhoahDude"],
];
const facingLeftOffCenter = [
  ...["4U", "BERN", "BOGGED", "Facepalm", "GandalfFace", "NOBULLY", "OhKrappa", "OsKrappa"],
  ...["POGOI", "POTATO", "SadBenis", "SHRUG", "SMUG", "SWEATY", "TIMID", "YEE"],
];
const facingRightOffCenter = ["WAG"];

const virusPicture = (names: string[], style: string) =>
  names
    .map((n) => picture(`.this.chat__emote_container--emote_${n}`, style, "mask-image: none;"))
    .join("");

const dankCentered = [
  ...["AngelThump", "Abathur", "BONK", "HEADSHOT", "DuckerZ", "YEE", "MASTERB8", "GODWOMAN"],
  ...["GODMAN", "KEKW", "HACKER", "RaveDoge", "PepoSleep", "NOTMYTEMPO", "OhKrappa", "Kreygasm"],
  ...["4Head", "PepoDance", "PeepoHappy"],
];
// Room around the emotes too wide for the picture behind them: [left, right].
const dankRoom: [string, number, number][] = [
  ["RaveDoge", 0, 16],
  ["DuckerZ", 0, 16],
  ["DOIT", 0, 16],
  ["AngelThump", 14, 0],
  ["BONK", 12, 0],
  ["GODWOMAN", 11, 15],
  ["HACKER", 9, 20],
  ["GameOfThrows", 0, 20],
  ["MASTERB8", 0, 20],
  ["HEADSHOT", 19, 0],
  ["Abathur", 29, 0],
];

interface Source {
  id: number;
  name: string;
  css: string;
  assets?: chatv1.StyleSheet_Asset[];
  extraWrapCount?: number;
  /** The higher, the nearer the emote; else in the order typed. */
  priority?: number;
}

const source: Source[] = [
  { id: 3000, name: "mirror", css: `.this { transform: scaleX(-1); }` },
  {
    id: 3001,
    name: "smol",
    css: `.this { transform: scaleX(0.5) scaleY(0.5); ${origin} } ${sides(-10)}`,
  },
  { id: 3002, name: "flip", css: `.this { transform: scaleY(-1); ${origin} }` },
  {
    id: 3003,
    name: "rain",
    css: weather("rain"),
    assets: [
      asset("rain-static.png", PNG, imgRainStatic, 64, 64),
      asset("rain.png", APNG, imgRain, 64, 64),
    ],
  },
  {
    id: 3004,
    name: "snow",
    css: weather("snow"),
    assets: [
      asset("snow-static.png", PNG, imgSnowStatic, 64, 64),
      asset("snow.png", APNG, imgSnow, 64, 64),
    ],
  },
  { id: 3005, name: "rustle", css: rustle },
  {
    id: 3006,
    name: "worth",
    css: `
.this { overflow: hidden; }
.this::before, .this::after {
  ${emoji("💰")} position: absolute; top: -25px; z-index: 2;
}
.this::before { left: -3px; animation: worth 0.5s 8; }
.this::after { right: -3px; animation: worth 0.5s 0.25s 8; }
.this:hover::before, .this:hover::after { animation-iteration-count: infinite; }
@keyframes worth { 0% { top: -25px; } 99% { top: 30px; } 100% { top: -25px; } }`,
    priority: 4,
  },
  {
    id: 3007,
    name: "dank",
    css: `
.this {
  box-sizing: border-box; min-width: 72px; padding-left: 20px; padding-right: 2px;
  animation: dank 1s 2;
}
.this.chat__emote_container--animated {
  animation-iteration-count: calc(var(--animation-duration-ms) * var(--animation-iterations) / 1000);
}
.this.chat__emote_container:hover { animation-iteration-count: infinite; }
.this::before {
  content: ""; position: absolute; left: 0; right: 0; bottom: 1px; height: 29px;
  background: url("dank.png") center no-repeat;
}
.this.chat__emote_container--emote_BONK { min-width: 100px; }
${emotes(dankCentered)} { padding-left: calc(36px - var(--width) / 2); }
${emotes(
  dankRoom.map(([n]) => n),
  "::before"
)} { background-size: cover; }
${dankRoom
  .map(([n, l, r]) => {
    const left = dankCentered.includes(n) ? `calc(${36 + l}px - var(--width) / 2)` : `${20 + l}px`;
    return `.this.chat__emote_container--emote_${n}.chat__emote_container { padding-left: ${left}; padding-right: ${2 + r}px; }`;
  })
  .join("\n")}
@keyframes dank { 0%, 100% { filter: hue-rotate(0deg); } 50% { filter: hue-rotate(360deg); } }`,
    assets: [asset("dank.png", PNG, imgDank, 72, 30)],
    priority: 3,
  },
  {
    id: 3008,
    name: "hyper",
    css: `
${rustle}
${picture(".this", "filter: drop-shadow(0px 0px 3px rgba(255, 255, 255, 0.7));", "filter: none;")}
.this .chat__emote::after {
  content: ""; position: absolute; top: 0; bottom: 0; left: 0; right: 0;
  background-image: inherit; background-position: inherit; background-repeat: no-repeat;
  filter: opacity(0.1) drop-shadow(0px 0px 0px red) drop-shadow(0px 0px 0px red)
    drop-shadow(0px 0px 0px red) drop-shadow(0px 0px 0px red);
  mix-blend-mode: color-dodge;
}`,
  },
  { id: 3009, name: "love", css: particles(emoji("💗")), priority: 4 },
  {
    id: 3010,
    name: "spin",
    css: `
.this { animation: spin linear 0.8s 3; transform-origin: 50% calc(var(--height) - ${LINE - 6}px); }
.this:hover { animation-iteration-count: infinite; }
@keyframes spin { 0% { transform: rotate(0deg); } 100% { transform: rotate(360deg); } }`,
  },
  {
    id: 3011,
    name: "wide",
    css: `.this { transform: scaleX(1.5) scaleY(0.8); ${origin} } ${sides(15)}`,
  },
  {
    id: 3012,
    name: "virus",
    css: `
.this { margin-left: 5px; }
.this.chat__emote_container--root { margin-left: 8px; }
.this::after {
  content: ""; position: absolute; left: calc(50% - 21px); bottom: 0; width: 32px; height: 32px;
  z-index: 1; pointer-events: none; background-image: url("virus.png");
}
${picture(
  ".this",
  `mask-image: url("virus_mask.png"); mask-position: calc(50% - 5px) 0px; mask-repeat: no-repeat;`,
  "mask-image: none;"
)}
${emotes([...facingLeft, ...facingLeftOffCenter], "::after")} {
  background-image: url("virus_left.png");
}
${emotes([...facingLeftOffCenter, ...facingRightOffCenter], "::after")} { left: calc(50% - 13px); }
${virusPicture(facingLeft, `mask-image: url("virus_mask_left.png"); mask-position: calc(50% - 4px) 0px;`)}
${virusPicture(facingLeftOffCenter, `mask-image: url("virus_mask_left.png"); mask-position: calc(50% + 4px) 0px;`)}
${virusPicture(facingRightOffCenter, `mask-position: calc(50% + 4px) 0px;`)}`,
    assets: [
      asset("virus.png", PNG, imgVirus, 32, 32),
      asset("virus_left.png", PNG, imgVirusLeft, 32, 32),
      asset("virus_mask.png", PNG, imgVirusMask, 32, 32),
      asset("virus_mask_left.png", PNG, imgVirusMaskLeft, 32, 32),
    ],
    priority: 2,
  },
  {
    id: 3013,
    name: "banned",
    css: `.this::after {
  content: ""; position: absolute; left: calc(50% - 16px); bottom: 0; width: 32px; height: 32px;
  z-index: 1; pointer-events: none; background-image: url("banned.png");
}`,
    assets: [asset("banned.png", PNG, imgBanned, 32, 32)],
    priority: 1,
  },
  {
    id: 3014,
    name: "lag",
    css: `
.this .chat__emote, .this .chat__emote_container--meme { animation: lag 4s 2; }
.this .chat__emote.chat__emote--animated { animation: none; }
@keyframes lag {
  ${lagFrames}
}`,
  },
  { id: 3015, name: "pause", css: playback("animation: none;") },
  {
    id: 3016,
    name: "slow",
    css: `${playback("animation-duration: calc(var(--animation-duration-ms) * 2ms);")}
${crossingSpeed("animation-duration: 12s;")}`,
  },
  {
    id: 3017,
    name: "fast",
    css: `${playback(`
  animation-duration: calc(var(--animation-duration-ms) * 0.5ms);
  animation-iteration-count: calc(
    var(--animation-iterations) * 2 + var(--animation-end-on-frame) / var(--animation-frame-count)
  );`)}
${playbackForever}
${crossingSpeed("animation-duration: 3s;")}`,
  },
  {
    id: 3018,
    name: "reverse",
    css: `${playback("animation-direction: var(--animation-reverse-direction);")}
${crossingSpeed("animation-direction: reverse;")}`,
  },
  {
    id: 3019,
    name: "jam",
    css: `
${particles(`content: ""; width: 22px; height: 22px; background: url("jam.svg") 0 0 / cover;`)}
.this { animation: jam 500ms 7; }
.this:hover { animation-iteration-count: infinite; }
@keyframes jam { 0% { transform: translateY(0); } 100% { transform: translateY(2px); } }`,
    assets: [asset("jam.svg", SVG, imgJam, 110, 110)],
    priority: 4,
  },
  {
    id: 3020,
    name: "pride",
    css: `.this::before {
  content: ""; position: absolute; left: -2px; right: -2px; bottom: 0; height: ${LINE}px;
  z-index: 0; pointer-events: none;
  background: linear-gradient(to bottom, rgba(255, 0, 0, 0.8) 16%, rgba(255, 165, 0, 0.8) 16% 33%,
    rgba(255, 255, 0, 0.8) 33% 50%, rgba(0, 255, 0, 0.8) 50% 66%, rgba(0, 0, 255, 0.8) 66% 83%,
    rgba(75, 0, 130, 0.8) 83%);
}`,
  },
  {
    id: 3021,
    name: "angel",
    css: `
.this { padding: 0 42px; animation: bounce 1.5s linear 4.43; }
.this::before, .this::after {
  content: ""; position: absolute; top: calc(var(--height) - 32px); width: 65px; height: 27px;
  background-image: image-set(url("angel-4x.png") 4x, url("angel-2x.png") 2x, url("angel-1x.png") 1x);
  animation-duration: 1.5s; animation-timing-function: linear; animation-iteration-count: 4.43;
  transform-origin: right center; transform-style: flat;
}
.this::before {
  left: -10px; animation-name: wing-l;
  transform: scaleX(0.92) translateZ(-100px) rotateZ(0deg) rotateY(24deg) rotateX(0deg);
}
.this::after {
  right: 55px; animation-name: wing-r;
  transform: scaleX(-0.92) translateZ(-100px) rotateZ(0deg) rotateY(24deg) rotateX(0deg);
}
${forever()}, ${forever("::before")}, ${forever("::after")} { animation-iteration-count: infinite; }
${wing("l", 1)}
${wing("r", -1)}
@keyframes bounce {
  0% { transform: translateY(2px); }
  50% { transform: translateY(-2px); }
  100% { transform: translateY(2px); }
}`,
    assets: [
      asset("angel-1x.png", PNG, imgAngel1x, 65, 27),
      asset("angel-2x.png", PNG, imgAngel2x, 130, 54),
      asset("angel-4x.png", PNG, imgAngel4x, 260, 108),
    ],
  },
  {
    id: 3022,
    name: "gold",
    // The glimmer is a background of the gold's, moved as chat-gui moves an
    // element inside it: 4 boxes wide, its middle 50px either side of the box's.
    css: `
.this { isolation: isolate; }
.this::before {
  content: ""; position: absolute; top: 0; left: 0; width: var(--width); height: var(--height);
  background:
    radial-gradient(farthest-corner at center, rgb(255, 255, 255) 1%, rgb(2, 2, 2) 33%) no-repeat,
    linear-gradient(45deg, hsl(44, 82%, 47%) 0%, hsl(49, 82%, 60%) 30%, hsl(58, 91%, 64%) 61%,
      hsl(57, 90%, 69%) 100%);
  background-size: 400% 400%, 100% 100%;
  background-position: 1000px 0px, 0px 0px;
  background-blend-mode: screen, normal;
  filter: blur(2px);
  transform: scale(1.1);
  mask-image: var(--background-image); mask-repeat: no-repeat;
  mask-size: var(--width) var(--height);
  animation: glimmer 5s linear infinite;
}
.this.chat__emote_container--animated::before {
  mask-size: var(--animation-spritesheet-width) var(--height);
  mask-position: calc(-1 * max(var(--animation-end-on-frame) - 1, 0) * var(--width)) 0px;
}
.this .chat__emote {
  animation: none; mix-blend-mode: color-burn;
  filter: contrast(125%) grayscale(100%) brightness(0.75);
}
@keyframes glimmer {
  0% {
    background-position:
      calc(var(--width) * -1.5 - 50px) calc(var(--height) * -1.5 + 50px), 0px 0px;
  }
  20% {
    background-position:
      calc(var(--width) * -1.5 + 50px) calc(var(--height) * -1.5 - 50px), 0px 0px;
  }
  20.01%, 100% { background-position: 1000px 0px, 0px 0px; }
}`,
    priority: 1000,
  },
  {
    id: 3023,
    name: "slide",
    css: crossing(
      "slide",
      "linear",
      "0% { transform: translate(-110%, 0); } 100% { transform: translate(110%, 0); }"
    ),
    extraWrapCount: 1,
  },
  {
    id: 3024,
    name: "peek",
    css: crossing(
      "peek",
      "ease-in-out",
      `0% { transform: translate(-110%, 0); } 50% { transform: translate(0%, 0); }
  100% { transform: translate(-110%, 0); }`
    ),
    extraWrapCount: 1,
  },
  { id: 3025, name: "blur", css: `.this { filter: blur(1px); }` },
  { id: 3026, name: "gray", css: `.this { filter: grayscale(100%); }` },
  {
    id: 3027,
    name: "noir",
    css: `
${weather("rain", 0)}
.this {
  margin-top: calc(var(--height) - 36px); padding: calc(36px - var(--height)) 2px 0;
  filter: grayscale(100%) contrast(2.2);
  mask-image: url("noise.svg"); mask-size: 300px 300px;
  animation: jitter 3s linear 2, lightning 6s linear;
}
${sides(-2)}
${forever()} { animation-iteration-count: infinite; }
@keyframes jitter {
  ${jitter()}
}
@keyframes lightning {
  0%, 3% { filter: grayscale(100%) contrast(2.2) brightness(1); }
  4% { filter: grayscale(100%) contrast(1.4) brightness(20); }
  6%, 9% { filter: grayscale(100%) contrast(2.2) brightness(1); }
  10% { filter: grayscale(100%) contrast(1.4) brightness(3); }
  12%, 100% { filter: grayscale(100%) contrast(2.2) brightness(1); }
}`,
    assets: [
      asset("noise.svg", SVG, imgNoise, 600, 600),
      asset("rain-static.png", PNG, imgRainStatic, 64, 64),
      asset("rain.png", APNG, imgRain, 64, 64),
    ],
  },
];

const modifiers = source.map(
  ({ id, css, assets = [], ...props }) =>
    new chatv1.Modifier({ ...props, id: BigInt(id), styleSheet: { css, assets } })
);

export default modifiers;
