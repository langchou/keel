import React, { useMemo } from 'react';
import '../styles/dino-avatar.css';

export type DinoSpecies =
  | 'stegosaurus'
  | 'triceratops'
  | 'pterosaur'
  | 'ankylosaurus'
  | 'brachiosaurus'
  | 'rex';

export type DinoPaletteId =
  | 'cobalt'
  | 'mint'
  | 'amber'
  | 'coral'
  | 'lavender'
  | 'sage'
  | 'rose'
  | 'slate';

export type DinoAccessory = 'none' | 'goggles' | 'headphones' | 'scarf' | 'crown' | 'sprout';

export type DinoAvatarState =
  | 'working'
  | 'starting'
  | 'waiting'
  | 'done'
  | 'blocked'
  | 'idle'
  | 'error';

export type DinoAvatarVariant = 'bare' | 'plate' | 'coordinator';

export interface DinoPalette {
  id: DinoPaletteId;
  name: string;
  zh: string;
  outline: string;
  body: string;
  bodyHi: string;
  bodyShade: string;
  crest: string;
  crestHi: string;
  belly: string;
  cheek: string;
  eye: string;
  plateTint: string;
}

export interface DinoTraits {
  species: DinoSpecies;
  speciesZh: string;
  speciesFullZh: string;
  palette: DinoPaletteId;
  paletteName: string;
  paletteZh: string;
  accessory: DinoAccessory;
  accessoryZh: string;
  summary: string;
}

export interface KeelDinoAvatarProps {
  seed: string;
  size?: number;
  state?: DinoAvatarState;
  variant?: DinoAvatarVariant;
  showDoneCheck?: boolean;
  className?: string;
  title?: string;
}

interface SpeciesSpec {
  id: DinoSpecies;
  zh: string;
  fullZh: string;
  eyeY: number;
  leftEyeX: number;
  rightEyeX: number;
  cheekY: number;
  leftCheekX: number;
  rightCheekX: number;
  mouthX: number;
  mouthY: number;
  crownX: number;
  crownY: number;
  sproutX: number;
  sproutY: number;
  gogglesY: number;
  gogglesL: number;
  gogglesR: number;
  hpY: number;
  hpL: number;
  hpR: number;
  scarfX: number;
  scarfY: number;
  scarfW: number;
}

const SPECIES_LIST: ReadonlyArray<SpeciesSpec> = [
  {
    id: 'stegosaurus',
    zh: '小剑龙',
    fullZh: '背脊小剑龙',
    eyeY: 10,
    leftEyeX: 7,
    rightEyeX: 15,
    cheekY: 12,
    leftCheekX: 5,
    rightCheekX: 17,
    mouthX: 11,
    mouthY: 12,
    crownX: 9,
    crownY: 2,
    sproutX: 10,
    sproutY: 1,
    gogglesY: 7,
    gogglesL: 6,
    gogglesR: 14,
    hpY: 8,
    hpL: 3,
    hpR: 19,
    scarfX: 6,
    scarfY: 13,
    scarfW: 12,
  },
  {
    id: 'triceratops',
    zh: '三角龙',
    fullZh: '三角小恐龙',
    eyeY: 10,
    leftEyeX: 7,
    rightEyeX: 15,
    cheekY: 12,
    leftCheekX: 5,
    rightCheekX: 17,
    mouthX: 11,
    mouthY: 13,
    crownX: 9,
    crownY: 2,
    sproutX: 10,
    sproutY: 1,
    gogglesY: 7,
    gogglesL: 6,
    gogglesR: 14,
    hpY: 9,
    hpL: 3,
    hpR: 19,
    scarfX: 6,
    scarfY: 14,
    scarfW: 12,
  },
  {
    id: 'pterosaur',
    zh: '小翼龙',
    fullZh: '双翼小恐龙',
    eyeY: 9,
    leftEyeX: 7,
    rightEyeX: 15,
    cheekY: 11,
    leftCheekX: 6,
    rightCheekX: 16,
    mouthX: 11,
    mouthY: 12,
    crownX: 9,
    crownY: 2,
    sproutX: 10,
    sproutY: 1,
    gogglesY: 6,
    gogglesL: 6,
    gogglesR: 14,
    hpY: 7,
    hpL: 4,
    hpR: 18,
    scarfX: 7,
    scarfY: 13,
    scarfW: 10,
  },
  {
    id: 'ankylosaurus',
    zh: '小甲龙',
    fullZh: '圆墩小甲龙',
    eyeY: 10,
    leftEyeX: 7,
    rightEyeX: 15,
    cheekY: 12,
    leftCheekX: 5,
    rightCheekX: 17,
    mouthX: 11,
    mouthY: 12,
    crownX: 9,
    crownY: 2,
    sproutX: 10,
    sproutY: 1,
    gogglesY: 7,
    gogglesL: 6,
    gogglesR: 14,
    hpY: 8,
    hpL: 3,
    hpR: 19,
    scarfX: 6,
    scarfY: 13,
    scarfW: 12,
  },
  {
    id: 'brachiosaurus',
    zh: '长颈龙',
    fullZh: '长颈小萌龙',
    eyeY: 7,
    leftEyeX: 8,
    rightEyeX: 14,
    cheekY: 9,
    leftCheekX: 7,
    rightCheekX: 15,
    mouthX: 11,
    mouthY: 9,
    crownX: 9,
    crownY: 0,
    sproutX: 10,
    sproutY: 0,
    gogglesY: 4,
    gogglesL: 7,
    gogglesR: 13,
    hpY: 5,
    hpL: 5,
    hpR: 17,
    scarfX: 8,
    scarfY: 12,
    scarfW: 8,
  },
  {
    id: 'rex',
    zh: '小霸王龙',
    fullZh: '圆头小霸王龙',
    eyeY: 8,
    leftEyeX: 6,
    rightEyeX: 16,
    cheekY: 10,
    leftCheekX: 5,
    rightCheekX: 17,
    mouthX: 11,
    mouthY: 11,
    crownX: 9,
    crownY: 1,
    sproutX: 10,
    sproutY: 1,
    gogglesY: 5,
    gogglesL: 5,
    gogglesR: 15,
    hpY: 6,
    hpL: 3,
    hpR: 19,
    scarfX: 7,
    scarfY: 13,
    scarfW: 10,
  },
];

const PALETTES: ReadonlyArray<DinoPalette> = [
  {
    id: 'cobalt',
    name: 'Cobalt Mist',
    zh: '蓝雾',
    outline: '#1a2740',
    body: '#4d8cf4',
    bodyHi: '#8abaff',
    bodyShade: '#3167c9',
    crest: '#f59e42',
    crestHi: '#ffd089',
    belly: '#eef5ff',
    cheek: '#f47b8c',
    eye: '#101624',
    plateTint: '#4d8cf4',
  },
  {
    id: 'mint',
    name: 'Mint Jade',
    zh: '薄荷翡翠',
    outline: '#182930',
    body: '#2fa99b',
    bodyHi: '#6cd9cc',
    bodyShade: '#207d73',
    crest: '#f08c42',
    crestHi: '#ffc482',
    belly: '#f6f1de',
    cheek: '#f27c84',
    eye: '#101822',
    plateTint: '#2fa99b',
  },
  {
    id: 'amber',
    name: 'Amber Honey',
    zh: '琥珀蜜糖',
    outline: '#302216',
    body: '#e59a2e',
    bodyHi: '#ffcb6b',
    bodyShade: '#b8721a',
    crest: '#e05d4f',
    crestHi: '#ff9a8a',
    belly: '#fff7df',
    cheek: '#ee6b6e',
    eye: '#1c1510',
    plateTint: '#e59a2e',
  },
  {
    id: 'coral',
    name: 'Coral Peach',
    zh: '珊瑚蜜桃',
    outline: '#361d22',
    body: '#eb7167',
    bodyHi: '#ffa69e',
    bodyShade: '#c24d46',
    crest: '#f5b841',
    crestHi: '#ffe08a',
    belly: '#fff1ea',
    cheek: '#ff5c77',
    eye: '#211316',
    plateTint: '#eb7167',
  },
  {
    id: 'lavender',
    name: 'Lavender Iris',
    zh: '薰衣草鸢尾',
    outline: '#221d3b',
    body: '#8c76eb',
    bodyHi: '#bcaeff',
    bodyShade: '#6450c2',
    crest: '#53c9b4',
    crestHi: '#96f0df',
    belly: '#f4f1ff',
    cheek: '#f280a6',
    eye: '#171329',
    plateTint: '#8c76eb',
  },
  {
    id: 'sage',
    name: 'Sage Moss',
    zh: '鼠尾草苔绿',
    outline: '#1d2d22',
    body: '#65a86b',
    bodyHi: '#9bd99f',
    bodyShade: '#47804d',
    crest: '#e3b341',
    crestHi: '#ffe082',
    belly: '#f3f8eb',
    cheek: '#f08080',
    eye: '#131f17',
    plateTint: '#65a86b',
  },
  {
    id: 'rose',
    name: 'Rose Quartz',
    zh: '蔷薇粉晶',
    outline: '#331c29',
    body: '#de6f9c',
    bodyHi: '#ffa8cb',
    bodyShade: '#b24b77',
    crest: '#64b5f6',
    crestHi: '#a8d9ff',
    belly: '#fff0f6',
    cheek: '#ff5c8a',
    eye: '#21121b',
    plateTint: '#de6f9c',
  },
  {
    id: 'slate',
    name: 'Slate Titanium',
    zh: '青石钛灰',
    outline: '#1b2330',
    body: '#6a7d99',
    bodyHi: '#9fb2cc',
    bodyShade: '#4b5c75',
    crest: '#4ec5d4',
    crestHi: '#94eaf5',
    belly: '#eef3f9',
    cheek: '#f08090',
    eye: '#111722',
    plateTint: '#6a7d99',
  },
];

const ACCESSORIES: ReadonlyArray<{ id: DinoAccessory; zh: string }> = [
  { id: 'none', zh: '' },
  { id: 'goggles', zh: '护目镜' },
  { id: 'headphones', zh: '小耳机' },
  { id: 'scarf', zh: '小领巾' },
  { id: 'crown', zh: '小皇冠' },
  { id: 'sprout', zh: '头顶小芽' },
];

/** Deterministic 32-bit FNV-1a hash with avalanche finalizer for uniform trait spread */
function fnv1a(input: string): number {
  let hash = 0x811c9dc5;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  hash ^= hash >>> 16;
  hash = Math.imul(hash, 0x85ebca6b);
  hash ^= hash >>> 13;
  hash = Math.imul(hash, 0xc2b2ae35);
  hash ^= hash >>> 16;
  return hash >>> 0;
}

function normalizeSeed(seed: string): string {
  const clean = (seed || '').trim().toLowerCase().replace(/^@+/, '');
  return clean || 'keel-dino';
}

function resolveDinoGenes(seed: string) {
  const norm = normalizeSeed(seed);
  const hSpecies = fnv1a(norm);
  const hPalette = fnv1a(`pal:${norm}`);
  const hAcc = fnv1a(`acc:${norm}`);
  const hPhase = fnv1a(`phase:${norm}`);

  const species = SPECIES_LIST[hSpecies % SPECIES_LIST.length];
  const palette = PALETTES[hPalette % PALETTES.length];
  const accEntry = ACCESSORIES[hAcc % ACCESSORIES.length];

  return {
    norm,
    species,
    palette,
    accessory: accEntry.id,
    accessoryZh: accEntry.zh,
    animDelayMs: -(hPhase % 1200),
    blinkDelayMs: -((hPhase >>> 4) % 5200),
  };
}

/**
 * Deterministic trait descriptor for tooltips and accessibility labels.
 * Returns species Chinese name (e.g. 小剑龙, 小翼龙, 三角龙) and palette/accessory metadata.
 */
export function describeDinoTraits(seed: string): DinoTraits {
  const genes = resolveDinoGenes(seed);
  const accPart = genes.accessoryZh ? ` · ${genes.accessoryZh}` : '';
  return {
    species: genes.species.id,
    speciesZh: genes.species.zh,
    speciesFullZh: genes.species.fullZh,
    palette: genes.palette.id,
    paletteName: genes.palette.name,
    paletteZh: genes.palette.zh,
    accessory: genes.accessory,
    accessoryZh: genes.accessoryZh,
    summary: `${genes.palette.zh}${genes.species.zh}${accPart}`,
  };
}

function DinoBody({
  species,
  palette: p,
}: {
  species: DinoSpecies;
  palette: DinoPalette;
}) {
  switch (species) {
    case 'stegosaurus':
      return (
        <>
          {/* Spiky wagging tail */}
          <g className="kda-tail">
            <rect x="21" y="13" width="1" height="1" fill={p.outline} />
            <rect x="20" y="14" width="1" height="1" fill={p.outline} />
            <rect x="21" y="14" width="1" height="1" fill={p.crestHi} />
            <rect x="22" y="14" width="1" height="1" fill={p.crest} />
            <rect x="23" y="15" width="1" height="2" fill={p.outline} />
            <rect x="19" y="15" width="4" height="2" fill={p.body} />
            <rect x="21" y="15" width="1" height="1" fill={p.bodyHi} />
            <rect x="20" y="17" width="3" height="1" fill={p.outline} />
          </g>

          {/* 3 Iconic Dorsal Keel Plates */}
          {/* Left plate */}
          <rect x="7" y="3" width="1" height="1" fill={p.outline} />
          <rect x="6" y="4" width="1" height="1" fill={p.outline} />
          <rect x="8" y="4" width="1" height="1" fill={p.outline} />
          <rect x="7" y="4" width="1" height="1" fill={p.crestHi} />
          {/* Center tall keel plate */}
          <rect x="11" y="2" width="2" height="1" fill={p.outline} />
          <rect x="10" y="3" width="1" height="2" fill={p.outline} />
          <rect x="13" y="3" width="1" height="2" fill={p.outline} />
          <rect x="11" y="3" width="1" height="2" fill={p.crestHi} />
          <rect x="12" y="3" width="1" height="2" fill={p.crest} />
          {/* Right plate */}
          <rect x="16" y="3" width="1" height="1" fill={p.outline} />
          <rect x="15" y="4" width="1" height="1" fill={p.outline} />
          <rect x="17" y="4" width="1" height="1" fill={p.outline} />
          <rect x="16" y="4" width="1" height="1" fill={p.crest} />

          {/* Chubby Head & Torso Outline */}
          <rect x="6" y="5" width="12" height="1" fill={p.outline} />
          <rect x="7" y="5" width="1" height="1" fill={p.crest} />
          <rect x="11" y="5" width="2" height="1" fill={p.crest} />
          <rect x="16" y="5" width="1" height="1" fill={p.crest} />

          <rect x="5" y="6" width="1" height="2" fill={p.outline} />
          <rect x="18" y="6" width="1" height="2" fill={p.outline} />
          <rect x="4" y="8" width="1" height="9" fill={p.outline} />
          <rect x="19" y="8" width="1" height="9" fill={p.outline} />
          <rect x="5" y="17" width="1" height="2" fill={p.outline} />
          <rect x="18" y="17" width="1" height="2" fill={p.outline} />
          <rect x="6" y="19" width="12" height="1" fill={p.outline} />

          {/* Main Body Fill & Shading */}
          <rect x="6" y="6" width="12" height="13" fill={p.body} />
          <rect x="5" y="8" width="1" height="9" fill={p.body} />
          <rect x="18" y="8" width="1" height="9" fill={p.body} />
          <rect x="7" y="6" width="3" height="1" fill={p.bodyHi} />
          <rect x="14" y="6" width="3" height="1" fill={p.bodyHi} />
          <rect x="6" y="7" width="1" height="1" fill={p.bodyHi} />
          <rect x="5" y="14" width="1" height="3" fill={p.bodyShade} />
          <rect x="6" y="17" width="2" height="2" fill={p.bodyShade} />
          <rect x="18" y="14" width="1" height="3" fill={p.bodyShade} />
          <rect x="16" y="17" width="2" height="2" fill={p.bodyShade} />

          {/* Warm Belly */}
          <rect x="9" y="14" width="6" height="1" fill={p.belly} />
          <rect x="8" y="15" width="8" height="3" fill={p.belly} />
          <rect x="9" y="18" width="6" height="1" fill={p.belly} />
          <rect x="10" y="16" width="4" height="1" fill={p.crestHi} opacity="0.45" />

          {/* Stubby Feet */}
          <rect x="6" y="19" width="1" height="2" fill={p.outline} />
          <rect x="9" y="19" width="1" height="2" fill={p.outline} />
          <rect x="7" y="19" width="2" height="2" fill={p.body} />
          <rect x="7" y="19" width="1" height="1" fill={p.bodyHi} />
          <rect x="7" y="21" width="2" height="1" fill={p.outline} />

          <rect x="14" y="19" width="1" height="2" fill={p.outline} />
          <rect x="17" y="19" width="1" height="2" fill={p.outline} />
          <rect x="15" y="19" width="2" height="2" fill={p.body} />
          <rect x="15" y="19" width="1" height="1" fill={p.bodyHi} />
          <rect x="15" y="21" width="2" height="1" fill={p.outline} />
        </>
      );

    case 'triceratops':
      return (
        <>
          {/* Cute wagging tail */}
          <g className="kda-tail">
            <rect x="19" y="15" width="2" height="1" fill={p.outline} />
            <rect x="21" y="16" width="1" height="2" fill={p.outline} />
            <rect x="19" y="16" width="2" height="2" fill={p.body} />
            <rect x="19" y="18" width="2" height="1" fill={p.outline} />
          </g>

          {/* Wide Scalloped Frill Behind Head */}
          <rect x="8" y="2" width="8" height="1" fill={p.outline} />
          <rect x="5" y="3" width="3" height="1" fill={p.outline} />
          <rect x="16" y="3" width="3" height="1" fill={p.outline} />
          <rect x="3" y="4" width="2" height="2" fill={p.outline} />
          <rect x="19" y="4" width="2" height="2" fill={p.outline} />
          <rect x="2" y="6" width="1" height="5" fill={p.outline} />
          <rect x="21" y="6" width="1" height="5" fill={p.outline} />
          <rect x="3" y="11" width="2" height="1" fill={p.outline} />
          <rect x="19" y="11" width="2" height="1" fill={p.outline} />

          <rect x="4" y="4" width="16" height="7" fill={p.bodyShade} />
          <rect x="3" y="6" width="1" height="5" fill={p.bodyShade} />
          <rect x="20" y="6" width="1" height="5" fill={p.bodyShade} />
          <rect x="8" y="3" width="8" height="2" fill={p.body} />
          {/* Scalloped crest accents on frill rim */}
          <rect x="4" y="5" width="1" height="1" fill={p.crestHi} />
          <rect x="9" y="3" width="1" height="1" fill={p.crestHi} />
          <rect x="14" y="3" width="1" height="1" fill={p.crestHi} />
          <rect x="19" y="5" width="1" height="1" fill={p.crest} />
          <rect x="3" y="8" width="1" height="1" fill={p.crest} />
          <rect x="20" y="8" width="1" height="1" fill={p.crest} />

          {/* Main Face & Torso */}
          <rect x="6" y="6" width="12" height="1" fill={p.outline} />
          <rect x="5" y="7" width="1" height="10" fill={p.outline} />
          <rect x="18" y="7" width="1" height="10" fill={p.outline} />
          <rect x="4" y="11" width="1" height="6" fill={p.outline} />
          <rect x="19" y="11" width="1" height="6" fill={p.outline} />
          <rect x="5" y="17" width="1" height="2" fill={p.outline} />
          <rect x="18" y="17" width="1" height="2" fill={p.outline} />
          <rect x="6" y="19" width="12" height="1" fill={p.outline} />

          <rect x="6" y="7" width="12" height="12" fill={p.body} />
          <rect x="5" y="11" width="1" height="6" fill={p.body} />
          <rect x="18" y="11" width="1" height="6" fill={p.body} />
          <rect x="8" y="7" width="8" height="1" fill={p.bodyHi} />
          <rect x="5" y="15" width="1" height="2" fill={p.bodyShade} />
          <rect x="6" y="17" width="2" height="2" fill={p.bodyShade} />
          <rect x="18" y="15" width="1" height="2" fill={p.bodyShade} />
          <rect x="16" y="17" width="2" height="2" fill={p.bodyShade} />

          {/* Two Prominent Cute Ivory Brow Horns */}
          <rect x="6" y="3" width="1" height="1" fill={p.outline} />
          <rect x="5" y="4" width="1" height="3" fill={p.outline} />
          <rect x="7" y="4" width="1" height="3" fill={p.outline} />
          <rect x="6" y="4" width="1" height="1" fill={p.belly} />
          <rect x="6" y="5" width="1" height="2" fill={p.crestHi} />

          <rect x="17" y="3" width="1" height="1" fill={p.outline} />
          <rect x="16" y="4" width="1" height="3" fill={p.outline} />
          <rect x="18" y="4" width="1" height="3" fill={p.outline} />
          <rect x="17" y="4" width="1" height="1" fill={p.belly} />
          <rect x="17" y="5" width="1" height="2" fill={p.crestHi} />

          {/* Tiny Cute Nose Horn Nub */}
          <rect x="11" y="11" width="2" height="1" fill={p.belly} />

          {/* Warm Belly */}
          <rect x="9" y="15" width="6" height="4" fill={p.belly} />
          <rect x="8" y="16" width="8" height="2" fill={p.belly} />

          {/* Sturdy Feet */}
          <rect x="6" y="19" width="1" height="2" fill={p.outline} />
          <rect x="9" y="19" width="1" height="2" fill={p.outline} />
          <rect x="7" y="19" width="2" height="2" fill={p.body} />
          <rect x="7" y="21" width="2" height="1" fill={p.outline} />

          <rect x="14" y="19" width="1" height="2" fill={p.outline} />
          <rect x="17" y="19" width="1" height="2" fill={p.outline} />
          <rect x="15" y="19" width="2" height="2" fill={p.body} />
          <rect x="15" y="21" width="2" height="1" fill={p.outline} />
        </>
      );

    case 'pterosaur':
      return (
        <>
          {/* Left Outstretched Cute Wing */}
          <g className="kda-wing-l">
            <rect x="1" y="9" width="4" height="1" fill={p.outline} />
            <rect x="0" y="10" width="1" height="3" fill={p.outline} />
            <rect x="1" y="13" width="1" height="2" fill={p.outline} />
            <rect x="2" y="15" width="1" height="1" fill={p.outline} />
            <rect x="3" y="14" width="1" height="1" fill={p.outline} />
            <rect x="4" y="15" width="1" height="1" fill={p.outline} />
            <rect x="1" y="10" width="4" height="1" fill={p.body} />
            <rect x="1" y="11" width="5" height="2" fill={p.crest} />
            <rect x="2" y="13" width="3" height="1" fill={p.crestHi} />
            <rect x="2" y="14" width="1" height="1" fill={p.crestHi} />
            <rect x="4" y="14" width="1" height="1" fill={p.crestHi} />
          </g>

          {/* Right Outstretched Cute Wing */}
          <g className="kda-wing-r">
            <rect x="19" y="9" width="4" height="1" fill={p.outline} />
            <rect x="23" y="10" width="1" height="3" fill={p.outline} />
            <rect x="22" y="13" width="1" height="2" fill={p.outline} />
            <rect x="21" y="15" width="1" height="1" fill={p.outline} />
            <rect x="20" y="14" width="1" height="1" fill={p.outline} />
            <rect x="19" y="15" width="1" height="1" fill={p.outline} />
            <rect x="19" y="10" width="4" height="1" fill={p.body} />
            <rect x="18" y="11" width="5" height="2" fill={p.crest} />
            <rect x="19" y="13" width="3" height="1" fill={p.crestHi} />
            <rect x="21" y="14" width="1" height="1" fill={p.crestHi} />
            <rect x="19" y="14" width="1" height="1" fill={p.crestHi} />
          </g>

          {/* Pointed Head Crest */}
          <rect x="11" y="1" width="2" height="1" fill={p.outline} />
          <rect x="10" y="2" width="1" height="1" fill={p.outline} />
          <rect x="13" y="2" width="1" height="1" fill={p.outline} />
          <rect x="9" y="3" width="1" height="2" fill={p.outline} />
          <rect x="14" y="3" width="1" height="2" fill={p.outline} />
          <rect x="11" y="2" width="1" height="3" fill={p.crestHi} />
          <rect x="12" y="2" width="1" height="3" fill={p.crest} />
          <rect x="10" y="3" width="1" height="2" fill={p.crestHi} />
          <rect x="13" y="3" width="1" height="2" fill={p.crest} />

          {/* Compact Round Body */}
          <rect x="7" y="5" width="10" height="1" fill={p.outline} />
          <rect x="10" y="5" width="4" height="1" fill={p.crest} />
          <rect x="6" y="6" width="1" height="2" fill={p.outline} />
          <rect x="17" y="6" width="1" height="2" fill={p.outline} />
          <rect x="5" y="8" width="1" height="9" fill={p.outline} />
          <rect x="18" y="8" width="1" height="9" fill={p.outline} />
          <rect x="6" y="17" width="1" height="2" fill={p.outline} />
          <rect x="17" y="17" width="1" height="2" fill={p.outline} />
          <rect x="7" y="19" width="10" height="1" fill={p.outline} />

          <rect x="7" y="6" width="10" height="13" fill={p.body} />
          <rect x="6" y="8" width="1" height="9" fill={p.body} />
          <rect x="17" y="8" width="1" height="9" fill={p.body} />
          <rect x="8" y="6" width="2" height="1" fill={p.bodyHi} />
          <rect x="14" y="6" width="2" height="1" fill={p.bodyHi} />
          <rect x="6" y="14" width="1" height="3" fill={p.bodyShade} />
          <rect x="17" y="14" width="1" height="3" fill={p.bodyShade} />

          {/* Warm Belly */}
          <rect x="9" y="14" width="6" height="5" fill={p.belly} />
          <rect x="8" y="15" width="8" height="3" fill={p.belly} />

          {/* Cute Little Golden Beak Accent */}
          <rect x="11" y="11" width="2" height="1" fill={p.crestHi} />

          {/* Cute Talon Perch Feet */}
          <rect x="7" y="19" width="1" height="2" fill={p.outline} />
          <rect x="10" y="19" width="1" height="2" fill={p.outline} />
          <rect x="8" y="19" width="2" height="2" fill={p.crest} />
          <rect x="8" y="21" width="2" height="1" fill={p.outline} />

          <rect x="13" y="19" width="1" height="2" fill={p.outline} />
          <rect x="16" y="19" width="1" height="2" fill={p.outline} />
          <rect x="14" y="19" width="2" height="2" fill={p.crest} />
          <rect x="14" y="21" width="2" height="1" fill={p.outline} />
        </>
      );

    case 'ankylosaurus':
      return (
        <>
          {/* Iconic Tail Club */}
          <g className="kda-tail">
            <rect x="20" y="13" width="3" height="1" fill={p.outline} />
            <rect x="19" y="14" width="1" height="1" fill={p.outline} />
            <rect x="23" y="14" width="1" height="2" fill={p.outline} />
            <rect x="20" y="16" width="3" height="1" fill={p.outline} />
            <rect x="19" y="15" width="2" height="2" fill={p.body} />
            <rect x="20" y="14" width="3" height="2" fill={p.crest} />
            <rect x="21" y="14" width="1" height="1" fill={p.crestHi} />
            <rect x="19" y="17" width="2" height="1" fill={p.outline} />
          </g>

          {/* Armored Top Studs */}
          <rect x="7" y="3" width="1" height="1" fill={p.outline} />
          <rect x="6" y="4" width="1" height="1" fill={p.outline} />
          <rect x="8" y="4" width="1" height="1" fill={p.outline} />
          <rect x="7" y="4" width="1" height="1" fill={p.crestHi} />

          <rect x="11" y="3" width="2" height="1" fill={p.outline} />
          <rect x="10" y="4" width="1" height="1" fill={p.outline} />
          <rect x="13" y="4" width="1" height="1" fill={p.outline} />
          <rect x="11" y="4" width="1" height="1" fill={p.crestHi} />
          <rect x="12" y="4" width="1" height="1" fill={p.crest} />

          <rect x="16" y="3" width="1" height="1" fill={p.outline} />
          <rect x="15" y="4" width="1" height="1" fill={p.outline} />
          <rect x="17" y="4" width="1" height="1" fill={p.outline} />
          <rect x="16" y="4" width="1" height="1" fill={p.crest} />

          {/* Cheek Side Armor Studs */}
          <rect x="2" y="10" width="1" height="2" fill={p.outline} />
          <rect x="3" y="9" width="1" height="1" fill={p.outline} />
          <rect x="3" y="12" width="1" height="1" fill={p.outline} />
          <rect x="3" y="10" width="1" height="2" fill={p.crestHi} />

          <rect x="21" y="10" width="1" height="2" fill={p.outline} />
          <rect x="20" y="9" width="1" height="1" fill={p.outline} />
          <rect x="20" y="12" width="1" height="1" fill={p.outline} />
          <rect x="20" y="10" width="1" height="2" fill={p.crest} />

          {/* Wide Plump Domed Shell Body */}
          <rect x="6" y="5" width="12" height="1" fill={p.outline} />
          <rect x="4" y="6" width="2" height="1" fill={p.outline} />
          <rect x="18" y="6" width="2" height="1" fill={p.outline} />
          <rect x="3" y="7" width="1" height="2" fill={p.outline} />
          <rect x="20" y="7" width="1" height="2" fill={p.outline} />
          <rect x="3" y="13" width="1" height="4" fill={p.outline} />
          <rect x="20" y="13" width="1" height="4" fill={p.outline} />
          <rect x="4" y="17" width="1" height="2" fill={p.outline} />
          <rect x="19" y="17" width="1" height="2" fill={p.outline} />
          <rect x="5" y="19" width="14" height="1" fill={p.outline} />

          <rect x="5" y="6" width="14" height="13" fill={p.body} />
          <rect x="4" y="7" width="1" height="10" fill={p.body} />
          <rect x="19" y="7" width="1" height="10" fill={p.body} />
          {/* Armored shell ridge highlight & decorative studs */}
          <rect x="6" y="6" width="12" height="1" fill={p.bodyHi} />
          <rect x="6" y="7" width="1" height="1" fill={p.crest} />
          <rect x="17" y="7" width="1" height="1" fill={p.crest} />
          <rect x="4" y="14" width="1" height="3" fill={p.bodyShade} />
          <rect x="5" y="17" width="2" height="2" fill={p.bodyShade} />
          <rect x="19" y="14" width="1" height="3" fill={p.bodyShade} />
          <rect x="17" y="17" width="2" height="2" fill={p.bodyShade} />

          {/* Wide Cozy Belly */}
          <rect x="8" y="14" width="8" height="5" fill={p.belly} />
          <rect x="9" y="16" width="6" height="1" fill={p.crestHi} opacity="0.4" />

          {/* Chunky Feet */}
          <rect x="5" y="19" width="1" height="2" fill={p.outline} />
          <rect x="8" y="19" width="1" height="2" fill={p.outline} />
          <rect x="6" y="19" width="2" height="2" fill={p.body} />
          <rect x="6" y="21" width="2" height="1" fill={p.outline} />

          <rect x="15" y="19" width="1" height="2" fill={p.outline} />
          <rect x="18" y="19" width="1" height="2" fill={p.outline} />
          <rect x="16" y="19" width="2" height="2" fill={p.body} />
          <rect x="16" y="21" width="2" height="1" fill={p.outline} />
        </>
      );

    case 'brachiosaurus':
      return (
        <>
          {/* Graceful Upturned Tail */}
          <g className="kda-tail">
            <rect x="20" y="13" width="2" height="1" fill={p.outline} />
            <rect x="22" y="14" width="1" height="2" fill={p.outline} />
            <rect x="19" y="14" width="1" height="1" fill={p.outline} />
            <rect x="21" y="16" width="1" height="2" fill={p.outline} />
            <rect x="19" y="18" width="2" height="1" fill={p.outline} />
            <rect x="20" y="14" width="2" height="2" fill={p.bodyHi} />
            <rect x="18" y="15" width="3" height="3" fill={p.body} />
          </g>

          {/* Cute Cowlick / Ahoge */}
          <rect x="11" y="0" width="2" height="1" fill={p.outline} />
          <rect x="10" y="1" width="1" height="2" fill={p.outline} />
          <rect x="13" y="1" width="1" height="1" fill={p.outline} />
          <rect x="11" y="1" width="2" height="1" fill={p.crestHi} />
          <rect x="11" y="2" width="1" height="1" fill={p.crest} />

          {/* High Rounded Head */}
          <rect x="8" y="3" width="8" height="1" fill={p.outline} />
          <rect x="11" y="3" width="1" height="1" fill={p.crest} />
          <rect x="7" y="4" width="1" height="1" fill={p.outline} />
          <rect x="16" y="4" width="1" height="1" fill={p.outline} />
          <rect x="6" y="5" width="1" height="5" fill={p.outline} />
          <rect x="17" y="5" width="1" height="5" fill={p.outline} />
          <rect x="7" y="10" width="1" height="1" fill={p.outline} />
          <rect x="16" y="10" width="1" height="1" fill={p.outline} />

          {/* Slender Neck Outlines */}
          <rect x="8" y="11" width="1" height="3" fill={p.outline} />
          <rect x="15" y="11" width="1" height="3" fill={p.outline} />

          {/* Plump Pear Lower Body Outlines */}
          <rect x="7" y="14" width="1" height="1" fill={p.outline} />
          <rect x="16" y="14" width="1" height="1" fill={p.outline} />
          <rect x="6" y="15" width="1" height="1" fill={p.outline} />
          <rect x="17" y="15" width="1" height="1" fill={p.outline} />
          <rect x="5" y="16" width="1" height="2" fill={p.outline} />
          <rect x="18" y="16" width="1" height="2" fill={p.outline} />
          <rect x="6" y="18" width="1" height="1" fill={p.outline} />
          <rect x="17" y="18" width="1" height="1" fill={p.outline} />
          <rect x="7" y="19" width="10" height="1" fill={p.outline} />

          {/* Body Fills */}
          <rect x="8" y="4" width="8" height="7" fill={p.body} />
          <rect x="7" y="5" width="1" height="5" fill={p.body} />
          <rect x="16" y="5" width="1" height="5" fill={p.body} />
          <rect x="9" y="11" width="6" height="4" fill={p.body} />
          <rect x="7" y="15" width="10" height="4" fill={p.body} />
          <rect x="6" y="16" width="1" height="2" fill={p.body} />
          <rect x="17" y="16" width="1" height="2" fill={p.body} />

          {/* Highlights & Cute Spots */}
          <rect x="9" y="4" width="6" height="1" fill={p.bodyHi} />
          <rect x="7" y="16" width="1" height="1" fill={p.crest} />
          <rect x="16" y="16" width="1" height="1" fill={p.crest} />
          <rect x="6" y="17" width="2" height="1" fill={p.bodyShade} />
          <rect x="16" y="17" width="2" height="1" fill={p.bodyShade} />

          {/* Long Throat & Belly Stripe */}
          <rect x="10" y="11" width="4" height="4" fill={p.belly} />
          <rect x="9" y="15" width="6" height="4" fill={p.belly} />

          {/* Feet */}
          <rect x="7" y="19" width="1" height="2" fill={p.outline} />
          <rect x="10" y="19" width="1" height="2" fill={p.outline} />
          <rect x="8" y="19" width="2" height="2" fill={p.body} />
          <rect x="8" y="21" width="2" height="1" fill={p.outline} />

          <rect x="13" y="19" width="1" height="2" fill={p.outline} />
          <rect x="16" y="19" width="1" height="2" fill={p.outline} />
          <rect x="14" y="19" width="2" height="2" fill={p.body} />
          <rect x="14" y="21" width="2" height="1" fill={p.outline} />
        </>
      );

    case 'rex':
      return (
        <>
          {/* Sturdy Tail */}
          <g className="kda-tail">
            <rect x="18" y="15" width="3" height="1" fill={p.outline} />
            <rect x="21" y="16" width="1" height="2" fill={p.outline} />
            <rect x="18" y="16" width="3" height="2" fill={p.body} />
            <rect x="20" y="16" width="1" height="1" fill={p.crestHi} />
            <rect x="18" y="18" width="3" height="1" fill={p.outline} />
          </g>

          {/* Tiny Head Crest Ridge */}
          <rect x="11" y="2" width="2" height="1" fill={p.outline} />
          <rect x="10" y="3" width="1" height="1" fill={p.outline} />
          <rect x="13" y="3" width="1" height="1" fill={p.outline} />
          <rect x="11" y="3" width="1" height="1" fill={p.crestHi} />
          <rect x="12" y="3" width="1" height="1" fill={p.crest} />

          {/* Big Chubby Round-Square T-Rex Head */}
          <rect x="6" y="4" width="12" height="1" fill={p.outline} />
          <rect x="11" y="4" width="2" height="1" fill={p.crest} />
          <rect x="5" y="5" width="1" height="1" fill={p.outline} />
          <rect x="18" y="5" width="1" height="1" fill={p.outline} />
          <rect x="4" y="6" width="1" height="6" fill={p.outline} />
          <rect x="19" y="6" width="1" height="6" fill={p.outline} />
          <rect x="5" y="12" width="1" height="1" fill={p.outline} />
          <rect x="18" y="12" width="1" height="1" fill={p.outline} />

          {/* Snug Compact Torso */}
          <rect x="6" y="13" width="1" height="6" fill={p.outline} />
          <rect x="17" y="13" width="1" height="6" fill={p.outline} />
          <rect x="7" y="19" width="10" height="1" fill={p.outline} />

          <rect x="6" y="5" width="12" height="8" fill={p.body} />
          <rect x="5" y="6" width="1" height="6" fill={p.body} />
          <rect x="18" y="6" width="1" height="6" fill={p.body} />
          <rect x="7" y="13" width="10" height="6" fill={p.body} />

          {/* Head Highlights & Jaw Shade */}
          <rect x="6" y="5" width="4" height="1" fill={p.bodyHi} />
          <rect x="14" y="5" width="4" height="1" fill={p.bodyHi} />
          <rect x="5" y="11" width="1" height="1" fill={p.bodyShade} />
          <rect x="18" y="11" width="1" height="1" fill={p.bodyShade} />
          <rect x="7" y="17" width="2" height="2" fill={p.bodyShade} />
          <rect x="15" y="17" width="2" height="2" fill={p.bodyShade} />

          {/* Belly */}
          <rect x="9" y="14" width="6" height="5" fill={p.belly} />

          {/* Iconic Adorable Mini T-Rex Claws */}
          <rect x="7" y="15" width="1" height="1" fill={p.bodyShade} />
          <rect x="8" y="15" width="1" height="1" fill={p.bodyHi} />
          <rect x="9" y="15" width="1" height="1" fill={p.crestHi} />
          <rect x="8" y="16" width="2" height="1" fill={p.outline} opacity="0.55" />

          <rect x="16" y="15" width="1" height="1" fill={p.bodyShade} />
          <rect x="15" y="15" width="1" height="1" fill={p.bodyHi} />
          <rect x="14" y="15" width="1" height="1" fill={p.crestHi} />
          <rect x="14" y="16" width="2" height="1" fill={p.outline} opacity="0.55" />

          {/* Chunky Feet with Mini Claws */}
          <rect x="6" y="19" width="1" height="2" fill={p.outline} />
          <rect x="9" y="19" width="1" height="2" fill={p.outline} />
          <rect x="7" y="19" width="2" height="2" fill={p.body} />
          <rect x="7" y="20" width="1" height="1" fill={p.belly} />
          <rect x="7" y="21" width="2" height="1" fill={p.outline} />

          <rect x="14" y="19" width="1" height="2" fill={p.outline} />
          <rect x="17" y="19" width="1" height="2" fill={p.outline} />
          <rect x="15" y="19" width="2" height="2" fill={p.body} />
          <rect x="16" y="20" width="1" height="1" fill={p.belly} />
          <rect x="15" y="21" width="2" height="1" fill={p.outline} />
        </>
      );
  }
}

function DinoFace({
  spec,
  palette: p,
  state,
}: {
  spec: SpeciesSpec;
  palette: DinoPalette;
  state: DinoAvatarState;
}) {
  const { eyeY, leftEyeX, rightEyeX, cheekY, leftCheekX, rightCheekX, mouthX, mouthY } = spec;

  return (
    <>
      {/* Rosy Pixel Cheeks */}
      <rect x={leftCheekX} y={cheekY} width="2" height="1" fill={p.cheek} opacity="0.85" />
      <rect x={rightCheekX} y={cheekY} width="2" height="1" fill={p.cheek} opacity="0.85" />

      {/* State-Driven Eyes & Expression */}
      {state === 'done' ? (
        <>
          {/* Happy curved ^ ^ eyes */}
          <rect x={leftEyeX - 1} y={eyeY + 1} width="1" height="1" fill={p.eye} />
          <rect x={leftEyeX} y={eyeY} width="1" height="1" fill={p.eye} />
          <rect x={leftEyeX + 1} y={eyeY + 1} width="1" height="1" fill={p.eye} />

          <rect x={rightEyeX} y={eyeY + 1} width="1" height="1" fill={p.eye} />
          <rect x={rightEyeX + 1} y={eyeY} width="1" height="1" fill={p.eye} />
          <rect x={rightEyeX + 2} y={eyeY + 1} width="1" height="1" fill={p.eye} />

          {/* Happy smile */}
          <rect x={mouthX} y={mouthY} width="2" height="1" fill={p.eye} />
        </>
      ) : state === 'working' || state === 'starting' ? (
        <>
          {/* Focused sparkly eyes with determined inner brow pixel */}
          <rect x={leftEyeX} y={eyeY} width="2" height="2" fill={p.eye} />
          <rect x={leftEyeX} y={eyeY} width="1" height="1" fill="#ffffff" />
          <rect x={leftEyeX + 1} y={eyeY - 1} width="1" height="1" fill={p.outline} opacity="0.72" />

          <rect x={rightEyeX} y={eyeY} width="2" height="2" fill={p.eye} />
          <rect x={rightEyeX} y={eyeY} width="1" height="1" fill="#ffffff" />
          <rect x={rightEyeX} y={eyeY - 1} width="1" height="1" fill={p.outline} opacity="0.72" />

          {/* Focused mouth (plus tiny rex fang!) */}
          <rect x={mouthX} y={mouthY} width="2" height="1" fill={p.bodyShade} />
          {spec.id === 'rex' && <rect x={mouthX - 1} y={mouthY} width="1" height="1" fill="#ffffff" />}

          {/* Live animated work sparkle pixel */}
          <g className="kda-spark">
            <rect x="20" y="3" width="1" height="3" fill="#fbbf24" />
            <rect x="19" y="4" width="3" height="1" fill="#fde68a" />
          </g>
        </>
      ) : state === 'blocked' ? (
        <>
          {/* Curious wide eyes */}
          <rect x={leftEyeX - 1} y={eyeY} width="3" height="2" fill="#ffffff" />
          <rect x={leftEyeX} y={eyeY} width="1" height="2" fill={p.eye} />

          <rect x={rightEyeX} y={eyeY} width="3" height="2" fill="#ffffff" />
          <rect x={rightEyeX + 1} y={eyeY} width="1" height="2" fill={p.eye} />

          {/* Curious 'o' mouth */}
          <rect x={mouthX} y={mouthY} width="2" height="1" fill={p.eye} />

          {/* Tiny crisp pixel '?' sparkle */}
          <g className="kda-question">
            <rect x="20" y="1" width="2" height="1" fill="#f59e0b" />
            <rect x="22" y="2" width="1" height="1" fill="#f59e0b" />
            <rect x="21" y="3" width="1" height="1" fill="#f59e0b" />
            <rect x="21" y="5" width="1" height="1" fill="#fbbf24" />
          </g>
        </>
      ) : state === 'error' ? (
        <>
          {/* Dizzy x x eyes */}
          <rect x={leftEyeX} y={eyeY} width="1" height="1" fill={p.eye} />
          <rect x={leftEyeX + 1} y={eyeY + 1} width="1" height="1" fill={p.eye} />
          <rect x={leftEyeX + 1} y={eyeY} width="1" height="1" fill={p.eye} opacity="0.45" />
          <rect x={leftEyeX} y={eyeY + 1} width="1" height="1" fill={p.eye} opacity="0.45" />

          <rect x={rightEyeX} y={eyeY} width="1" height="1" fill={p.eye} />
          <rect x={rightEyeX + 1} y={eyeY + 1} width="1" height="1" fill={p.eye} />
          <rect x={rightEyeX + 1} y={eyeY} width="1" height="1" fill={p.eye} opacity="0.45" />
          <rect x={rightEyeX} y={eyeY + 1} width="1" height="1" fill={p.eye} opacity="0.45" />

          {/* Flat oops mouth */}
          <rect x={mouthX} y={mouthY} width="2" height="1" fill={p.eye} />

          {/* Cute pixel sweat drop */}
          <rect x="19" y="5" width="1" height="1" fill="#bae6fd" />
          <rect x="18" y="6" width="3" height="2" fill="#60a5fa" />
          <rect x="19" y="6" width="1" height="1" fill="#e0f2fe" />
        </>
      ) : (
        <>
          {/* Calm cute eyes with pure-CSS natural blink */}
          <g className="kda-eyes-open">
            <rect x={leftEyeX} y={eyeY} width="2" height="2" fill={p.eye} />
            <rect x={leftEyeX} y={eyeY} width="1" height="1" fill="#ffffff" />
            <rect x={rightEyeX} y={eyeY} width="2" height="2" fill={p.eye} />
            <rect x={rightEyeX} y={eyeY} width="1" height="1" fill="#ffffff" />
          </g>
          <g className="kda-eyes-blink">
            <rect x={leftEyeX} y={eyeY + 1} width="2" height="1" fill={p.eye} />
            <rect x={rightEyeX} y={eyeY + 1} width="2" height="1" fill={p.eye} />
          </g>
          {/* Gentle tiny smile */}
          <rect x={mouthX} y={mouthY} width="2" height="1" fill={p.bodyShade} />
          {spec.id === 'rex' && <rect x={mouthX - 1} y={mouthY} width="1" height="1" fill="#ffffff" />}
        </>
      )}
    </>
  );
}

function DinoAccessoryLayer({
  accessory,
  spec,
  palette: p,
}: {
  accessory: DinoAccessory;
  spec: SpeciesSpec;
  palette: DinoPalette;
}) {
  if (accessory === 'none') return null;

  switch (accessory) {
    case 'goggles': {
      const y = spec.gogglesY;
      const lx = spec.gogglesL;
      const rx = spec.gogglesR;
      return (
        <g>
          {/* Goggle strap */}
          <rect x={lx - 1} y={y + 1} width={rx - lx + 6} height="1" fill={p.outline} />
          {/* Left lens */}
          <rect x={lx} y={y} width="4" height="3" fill="#d97706" />
          <rect x={lx + 1} y={y + 1} width="2" height="1" fill="#bae6fd" />
          <rect x={lx + 1} y={y + 1} width="1" height="1" fill="#ffffff" />
          {/* Right lens */}
          <rect x={rx} y={y} width="4" height="3" fill="#d97706" />
          <rect x={rx + 1} y={y + 1} width="2" height="1" fill="#bae6fd" />
          <rect x={rx + 1} y={y + 1} width="1" height="1" fill="#ffffff" />
        </g>
      );
    }

    case 'headphones': {
      const y = spec.hpY;
      const lx = spec.hpL;
      const rx = spec.hpR;
      const bandY = Math.max(1, y - 4);
      return (
        <g>
          {/* Top arc band */}
          <rect x={lx + 2} y={bandY} width={rx - lx - 2} height="1" fill={p.outline} />
          <rect x={lx + 3} y={bandY} width={Math.max(2, rx - lx - 4)} height="1" fill="#64748b" />
          <rect x={lx + 1} y={bandY + 1} width="1" height={y - bandY} fill={p.outline} />
          <rect x={rx} y={bandY + 1} width="1" height={y - bandY} fill={p.outline} />
          {/* Left earcup */}
          <rect x={lx} y={y} width="2" height="4" fill={p.outline} />
          <rect x={lx} y={y + 1} width="1" height="2" fill={p.crestHi} />
          {/* Right earcup */}
          <rect x={rx} y={y} width="2" height="4" fill={p.outline} />
          <rect x={rx + 1} y={y + 1} width="1" height="2" fill={p.crestHi} />
        </g>
      );
    }

    case 'scarf': {
      const { scarfX: x, scarfY: y, scarfW: w } = spec;
      return (
        <g>
          <rect x={x} y={y} width={w} height="2" fill={p.crest} />
          <rect x={x + 1} y={y} width={Math.max(2, w - 2)} height="1" fill={p.crestHi} />
          {/* Cute dangling scarf knot tail */}
          <rect x={x + w - 3} y={y + 2} width="2" height="2" fill={p.crest} />
          <rect x={x + w - 3} y={y + 2} width="1" height="1" fill={p.crestHi} />
        </g>
      );
    }

    case 'crown': {
      const { crownX: x, crownY: y } = spec;
      return (
        <g>
          {/* 3-point golden pixel crown */}
          <rect x={x} y={y + 1} width="6" height="2" fill="#f59e0b" />
          <rect x={x} y={y} width="1" height="1" fill="#fde047" />
          <rect x={x + 2} y={y} width="2" height="1" fill="#fde047" />
          <rect x={x + 5} y={y} width="1" height="1" fill="#fde047" />
          <rect x={x + 1} y={y + 2} width="4" height="1" fill="#d97706" />
          <rect x={x + 2} y={y + 1} width="2" height="1" fill="#fef08a" />
        </g>
      );
    }

    case 'sprout': {
      const { sproutX: x, sproutY: y } = spec;
      return (
        <g>
          {/* Stem */}
          <rect x={x + 1} y={y + 2} width="1" height="2" fill="#15803d" />
          {/* Left leaf */}
          <rect x={x - 1} y={y + 1} width="2" height="1" fill="#22c55e" />
          <rect x={x} y={y} width="1" height="1" fill="#86efac" />
          {/* Right leaf */}
          <rect x={x + 2} y={y + 1} width="2" height="1" fill="#4ade80" />
          <rect x={x + 2} y={y} width="1" height="1" fill="#bbf7d0" />
        </g>
      );
    }
  }
}

export const KeelDinoAvatar = React.memo(function KeelDinoAvatar({
  seed,
  size = 24,
  state = 'idle',
  variant = 'bare',
  showDoneCheck = false,
  className,
  title,
}: KeelDinoAvatarProps) {
  const genes = useMemo(() => resolveDinoGenes(seed), [seed]);
  const effectiveAccessory: DinoAccessory =
    variant === 'coordinator' ? 'crown' : genes.accessory;

  const isPlate = variant === 'plate' || variant === 'coordinator';
  const svgSize = isPlate ? Math.max(14, Math.round(size * 0.82)) : size;
  const resolvedTitle =
    title ?? `${genes.palette.zh}${genes.species.zh}${effectiveAccessory !== 'none' ? ` · ${ACCESSORIES.find((a) => a.id === effectiveAccessory)?.zh ?? ''}` : ''}`;

  const wrapStyle = useMemo(
    () =>
      ({
        width: size,
        height: size,
        '--kda-plate-tint': genes.palette.plateTint,
        '--kda-anim-delay': `${genes.animDelayMs}ms`,
        '--kda-blink-delay': `${genes.blinkDelayMs}ms`,
      }) as React.CSSProperties,
    [size, genes.palette.plateTint, genes.animDelayMs, genes.blinkDelayMs],
  );

  const classes = [
    'kda-wrap',
    `variant-${variant}`,
    `is-${state}`,
    className || '',
  ]
    .filter(Boolean)
    .join(' ');

  return (
    <span
      className={classes}
      style={wrapStyle}
      title={resolvedTitle}
      aria-hidden={title ? undefined : true}
    >
      <svg
        width={svgSize}
        height={svgSize}
        viewBox="0 0 24 24"
        shapeRendering="crispEdges"
        className="kda-svg"
        aria-hidden="true"
      >
        <g className="kda-body-anim">
          <DinoBody species={genes.species.id} palette={genes.palette} />
          <DinoFace spec={genes.species} palette={genes.palette} state={state} />
          <DinoAccessoryLayer
            accessory={effectiveAccessory}
            spec={genes.species}
            palette={genes.palette}
          />
        </g>
      </svg>

      {showDoneCheck && state === 'done' && (
        <span className="kda-done-badge" aria-hidden="true">
          <svg width="7" height="7" viewBox="0 0 8 8" fill="none">
            <path
              d="M1.5 4.2L3.2 5.9L6.5 2.2"
              stroke="currentColor"
              strokeWidth="1.6"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        </span>
      )}
    </span>
  );
});
