/**
 * Zero-dependency ISO/IEC 18004 QR Code encoder (Versions 1–40, Byte mode, ECC L/M/Q/H).
 * Produces an exact boolean module matrix suitable for crisp monochrome SVG rendering.
 */

export type QrEccLevel = 'L' | 'M' | 'Q' | 'H';

export interface QrMatrix {
  version: number;
  size: number;
  modules: boolean[][];
}

// Format bits indicator per ISO/IEC 18004 Table 12: L=01, M=00, Q=11, H=10
const ECC_FORMAT_BITS: Record<QrEccLevel, number> = {
  L: 1,
  M: 0,
  Q: 3,
  H: 2,
};

const ECC_INDEX: Record<QrEccLevel, number> = {
  L: 0,
  M: 1,
  Q: 2,
  H: 3,
};

// ISO/IEC 18004 Table 9 — ECC codewords per block [eclIndex][version] (index 0 unused)
const ECC_CODEWORDS_PER_BLOCK: ReadonlyArray<ReadonlyArray<number>> = [
  // L
  [-1, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28, 30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
  // M
  [-1, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28],
  // Q
  [-1, 13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30, 30, 30, 30, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
  // H
  [-1, 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
];

// ISO/IEC 18004 Table 9 — Number of error correction blocks [eclIndex][version]
const NUM_ERROR_CORRECTION_BLOCKS: ReadonlyArray<ReadonlyArray<number>> = [
  // L
  [-1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13, 14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25],
  // M
  [-1, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49],
  // Q
  [-1, 1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29, 34, 34, 35, 38, 40, 43, 45, 48, 51, 53, 56, 59, 62, 65, 68],
  // H
  [-1, 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32, 35, 37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81],
];

const PENALTY_N1 = 3;
const PENALTY_N2 = 3;
const PENALTY_N3 = 40;
const PENALTY_N4 = 10;

function getNumRawDataModules(ver: number): number {
  let result = (16 * ver + 128) * ver + 64;
  if (ver >= 2) {
    const numAlign = Math.floor(ver / 7) + 2;
    result -= (25 * numAlign - 10) * numAlign - 55;
    if (ver >= 7) {
      result -= 36;
    }
  }
  return result;
}

function getNumDataCodewords(ver: number, ecl: QrEccLevel): number {
  const idx = ECC_INDEX[ecl];
  return (
    Math.floor(getNumRawDataModules(ver) / 8) -
    ECC_CODEWORDS_PER_BLOCK[idx][ver] * NUM_ERROR_CORRECTION_BLOCKS[idx][ver]
  );
}

function getAlignmentPatternPositions(ver: number): number[] {
  if (ver === 1) return [];
  const numAlign = Math.floor(ver / 7) + 2;
  const step =
    ver === 32 ? 26 : Math.ceil((ver * 4 + 4) / (numAlign * 2 - 2)) * 2;
  const result = [6];
  for (let pos = ver * 4 + 10; result.length < numAlign; pos -= step) {
    result.splice(1, 0, pos);
  }
  return result;
}

function gfMul(x: number, y: number): number {
  let z = 0;
  for (let i = 7; i >= 0; i--) {
    z = (z << 1) ^ ((z >>> 7) * 0x11d);
    z ^= ((y >>> i) & 1) * x;
  }
  return z;
}

function rsComputeDivisor(degree: number): Uint8Array {
  const result = new Uint8Array(degree);
  result[degree - 1] = 1;
  let root = 1;
  for (let i = 0; i < degree; i++) {
    for (let j = 0; j < degree; j++) {
      result[j] = gfMul(result[j], root);
      if (j + 1 < degree) {
        result[j] ^= result[j + 1];
      }
    }
    root = gfMul(root, 0x02);
  }
  return result;
}

function rsComputeRemainder(data: Uint8Array, divisor: Uint8Array): Uint8Array {
  const result = new Uint8Array(divisor.length);
  for (let i = 0; i < data.length; i++) {
    const factor = data[i] ^ result[0];
    result.copyWithin(0, 1);
    result[result.length - 1] = 0;
    for (let j = 0; j < divisor.length; j++) {
      result[j] ^= gfMul(divisor[j], factor);
    }
  }
  return result;
}

function appendBits(val: number, len: number, bb: number[]): void {
  for (let i = len - 1; i >= 0; i--) {
    bb.push((val >>> i) & 1);
  }
}

function buildDataCodewords(bytes: Uint8Array, ver: number, ecl: QrEccLevel): Uint8Array {
  const dataCapacityBits = getNumDataCodewords(ver, ecl) * 8;
  const ccBits = ver <= 9 ? 8 : 16;
  const bb: number[] = [];

  // Byte mode indicator (0100) + char count + payload bytes
  appendBits(0b0100, 4, bb);
  appendBits(bytes.length, ccBits, bb);
  for (let i = 0; i < bytes.length; i++) {
    appendBits(bytes[i], 8, bb);
  }

  // Terminator (up to 4 zero bits)
  appendBits(0, Math.min(4, dataCapacityBits - bb.length), bb);
  // Pad to byte boundary
  appendBits(0, (8 - (bb.length % 8)) % 8, bb);
  // Pad with alternating 0xEC, 0x11
  for (let padByte = 0xec; bb.length < dataCapacityBits; padByte ^= 0xec ^ 0x11) {
    appendBits(padByte, 8, bb);
  }

  const out = new Uint8Array(bb.length / 8);
  for (let i = 0; i < bb.length; i++) {
    out[i >>> 3] |= bb[i] << (7 - (i & 7));
  }
  return out;
}

function addEccAndInterleave(data: Uint8Array, ver: number, ecl: QrEccLevel): Uint8Array {
  const idx = ECC_INDEX[ecl];
  const numBlocks = NUM_ERROR_CORRECTION_BLOCKS[idx][ver];
  const blockEccLen = ECC_CODEWORDS_PER_BLOCK[idx][ver];
  const rawCodewords = Math.floor(getNumRawDataModules(ver) / 8);
  const numShortBlocks = numBlocks - (rawCodewords % numBlocks);
  const shortBlockLen = Math.floor(rawCodewords / numBlocks);

  const blocks: Uint8Array[] = [];
  const rsDiv = rsComputeDivisor(blockEccLen);
  let k = 0;
  for (let i = 0; i < numBlocks; i++) {
    const datLen = shortBlockLen - blockEccLen + (i < numShortBlocks ? 0 : 1);
    const dat = data.subarray(k, k + datLen);
    k += datLen;
    const ecc = rsComputeRemainder(dat, rsDiv);
    const full = new Uint8Array(shortBlockLen + 1);
    full.set(dat, 0);
    if (i < numShortBlocks) {
      // Reserve index (shortBlockLen - blockEccLen) as dummy slot for short blocks
      full.set(ecc, shortBlockLen - blockEccLen + 1);
    } else {
      full.set(ecc, shortBlockLen - blockEccLen + 1);
    }
    blocks.push(full);
  }

  const result = new Uint8Array(rawCodewords);
  let outIdx = 0;
  for (let i = 0; i < blocks[0].length; i++) {
    for (let j = 0; j < blocks.length; j++) {
      if (i !== shortBlockLen - blockEccLen || j >= numShortBlocks) {
        result[outIdx++] = blocks[j][i];
      }
    }
  }
  return result;
}

function drawFunctionPatterns(
  ver: number,
  ecl: QrEccLevel,
  modules: boolean[][],
  isFunction: boolean[][],
): void {
  const size = modules.length;
  const setFunc = (x: number, y: number, dark: boolean) => {
    modules[y][x] = dark;
    isFunction[y][x] = true;
  };

  // Timing patterns
  for (let i = 0; i < size; i++) {
    setFunc(6, i, i % 2 === 0);
    setFunc(i, 6, i % 2 === 0);
  }

  // 3 Finder patterns + separators
  const drawFinder = (cx: number, cy: number) => {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const dist = Math.max(Math.abs(dx), Math.abs(dy));
        const xx = cx + dx;
        const yy = cy + dy;
        if (xx >= 0 && xx < size && yy >= 0 && yy < size) {
          setFunc(xx, yy, dist !== 2 && dist !== 4);
        }
      }
    }
  };
  drawFinder(3, 3);
  drawFinder(size - 4, 3);
  drawFinder(3, size - 4);

  // Alignment patterns
  const alignPos = getAlignmentPatternPositions(ver);
  const numAlign = alignPos.length;
  for (let i = 0; i < numAlign; i++) {
    for (let j = 0; j < numAlign; j++) {
      if (
        (i === 0 && j === 0) ||
        (i === 0 && j === numAlign - 1) ||
        (i === numAlign - 1 && j === 0)
      ) {
        continue;
      }
      const cx = alignPos[i];
      const cy = alignPos[j];
      for (let dy = -2; dy <= 2; dy++) {
        for (let dx = -2; dx <= 2; dx++) {
          setFunc(cx + dx, cy + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
        }
      }
    }
  }

  // Reserve format bits (dummy mask 0) & version bits
  drawFormatBits(ecl, 0, modules, isFunction);
  if (ver >= 7) {
    drawVersionBits(ver, modules, isFunction);
  }
}

function drawFormatBits(
  ecl: QrEccLevel,
  mask: number,
  modules: boolean[][],
  isFunction: boolean[][],
): void {
  const size = modules.length;
  const data = (ECC_FORMAT_BITS[ecl] << 3) | mask;
  let rem = data;
  for (let i = 0; i < 10; i++) {
    rem = (rem << 1) ^ ((rem >>> 9) * 0x537);
  }
  const bits = ((data << 10) | rem) ^ 0x5412;

  const setFunc = (x: number, y: number, dark: boolean) => {
    modules[y][x] = dark;
    isFunction[y][x] = true;
  };

  // First copy
  for (let i = 0; i <= 5; i++) setFunc(8, i, ((bits >>> i) & 1) !== 0);
  setFunc(8, 7, ((bits >>> 6) & 1) !== 0);
  setFunc(8, 8, ((bits >>> 7) & 1) !== 0);
  setFunc(7, 8, ((bits >>> 8) & 1) !== 0);
  for (let i = 9; i < 15; i++) setFunc(14 - i, 8, ((bits >>> i) & 1) !== 0);

  // Second copy
  for (let i = 0; i < 8; i++) setFunc(size - 1 - i, 8, ((bits >>> i) & 1) !== 0);
  for (let i = 8; i < 15; i++) setFunc(8, size - 15 + i, ((bits >>> i) & 1) !== 0);
  // Fixed dark module
  setFunc(8, size - 8, true);
}

function drawVersionBits(ver: number, modules: boolean[][], isFunction: boolean[][]): void {
  const size = modules.length;
  let rem = ver;
  for (let i = 0; i < 12; i++) {
    rem = (rem << 1) ^ ((rem >>> 11) * 0x1f25);
  }
  const bits = (ver << 12) | rem;
  for (let i = 0; i < 18; i++) {
    const bit = ((bits >>> i) & 1) !== 0;
    const a = size - 11 + (i % 3);
    const b = Math.floor(i / 3);
    modules[b][a] = bit;
    isFunction[b][a] = true;
    modules[a][b] = bit;
    isFunction[a][b] = true;
  }
}

function drawCodewords(
  codewords: Uint8Array,
  modules: boolean[][],
  isFunction: boolean[][],
): void {
  const size = modules.length;
  let bitIdx = 0;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let vert = 0; vert < size; vert++) {
      for (let j = 0; j < 2; j++) {
        const x = right - j;
        const upward = ((right + 1) & 2) === 0;
        const y = upward ? size - 1 - vert : vert;
        if (!isFunction[y][x] && bitIdx < codewords.length * 8) {
          modules[y][x] = ((codewords[bitIdx >>> 3] >>> (7 - (bitIdx & 7))) & 1) !== 0;
          bitIdx++;
        }
      }
    }
  }
}

function applyMask(mask: number, modules: boolean[][], isFunction: boolean[][]): void {
  const size = modules.length;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      if (isFunction[y][x]) continue;
      let invert = false;
      switch (mask) {
        case 0:
          invert = (x + y) % 2 === 0;
          break;
        case 1:
          invert = y % 2 === 0;
          break;
        case 2:
          invert = x % 3 === 0;
          break;
        case 3:
          invert = (x + y) % 3 === 0;
          break;
        case 4:
          invert = (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0;
          break;
        case 5:
          invert = ((x * y) % 2) + ((x * y) % 3) === 0;
          break;
        case 6:
          invert = (((x * y) % 2) + ((x * y) % 3)) % 2 === 0;
          break;
        case 7:
          invert = (((x + y) % 2) + ((x * y) % 3)) % 2 === 0;
          break;
      }
      if (invert) {
        modules[y][x] = !modules[y][x];
      }
    }
  }
}

function finderPenaltyCountPatterns(runHistory: number[]): number {
  const n = runHistory[1];
  const core =
    n > 0 &&
    runHistory[2] === n &&
    runHistory[3] === n * 3 &&
    runHistory[4] === n &&
    runHistory[5] === n;
  return (
    (core && runHistory[0] >= n * 4 && runHistory[6] >= n ? 1 : 0) +
    (core && runHistory[6] >= n * 4 && runHistory[0] >= n ? 1 : 0)
  );
}

function finderPenaltyAddHistory(currentRunLength: number, runHistory: number[]): void {
  runHistory.pop();
  runHistory.unshift(currentRunLength);
}

function finderPenaltyTerminateAndCount(
  currentRunColor: boolean,
  currentRunLength: number,
  runHistory: number[],
  size: number,
): number {
  let len = currentRunLength;
  if (currentRunColor) {
    finderPenaltyAddHistory(len, runHistory);
    len = 0;
  }
  len += size;
  finderPenaltyAddHistory(len, runHistory);
  return finderPenaltyCountPatterns(runHistory);
}

function getPenaltyScore(modules: boolean[][]): number {
  const size = modules.length;
  let result = 0;

  // Adjacent modules in row having same color, and finder-like patterns
  for (let y = 0; y < size; y++) {
    let runColor = false;
    let runX = 0;
    const runHistory = [0, 0, 0, 0, 0, 0, 0];
    for (let x = 0; x < size; x++) {
      if (modules[y][x] === runColor) {
        runX++;
        if (runX === 5) result += PENALTY_N1;
        else if (runX > 5) result++;
      } else {
        finderPenaltyAddHistory(runX, runHistory);
        if (!runColor) {
          result += finderPenaltyCountPatterns(runHistory) * PENALTY_N3;
        }
        runColor = modules[y][x];
        runX = 1;
      }
    }
    result += finderPenaltyTerminateAndCount(runColor, runX, runHistory, size) * PENALTY_N3;
  }

  // Adjacent modules in column having same color, and finder-like patterns
  for (let x = 0; x < size; x++) {
    let runColor = false;
    let runY = 0;
    const runHistory = [0, 0, 0, 0, 0, 0, 0];
    for (let y = 0; y < size; y++) {
      if (modules[y][x] === runColor) {
        runY++;
        if (runY === 5) result += PENALTY_N1;
        else if (runY > 5) result++;
      } else {
        finderPenaltyAddHistory(runY, runHistory);
        if (!runColor) {
          result += finderPenaltyCountPatterns(runHistory) * PENALTY_N3;
        }
        runColor = modules[y][x];
        runY = 1;
      }
    }
    result += finderPenaltyTerminateAndCount(runColor, runY, runHistory, size) * PENALTY_N3;
  }

  // 2x2 blocks of modules having same color
  for (let y = 0; y < size - 1; y++) {
    for (let x = 0; x < size - 1; x++) {
      const c = modules[y][x];
      if (c === modules[y][x + 1] && c === modules[y + 1][x] && c === modules[y + 1][x + 1]) {
        result += PENALTY_N2;
      }
    }
  }

  // Balance of dark and light modules
  let dark = 0;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      if (modules[y][x]) dark++;
    }
  }
  const total = size * size;
  const k = Math.ceil(Math.abs(dark * 20 - total * 10) / total) - 1;
  result += k * PENALTY_N4;
  return result;
}

/**
 * Encodes a UTF-8 string into a spec-compliant QR Code matrix using the minimal version.
 */
export function encodeQrCode(text: string, ecl: QrEccLevel = 'M'): QrMatrix {
  const bytes = new TextEncoder().encode(text);

  let version = 0;
  for (let v = 1; v <= 40; v++) {
    const ccBits = v <= 9 ? 8 : 16;
    const neededBits = 4 + ccBits + bytes.length * 8;
    if (neededBits <= getNumDataCodewords(v, ecl) * 8) {
      version = v;
      break;
    }
  }
  if (version === 0) {
    throw new Error('QR payload exceeds maximum capacity');
  }

  const dataCodewords = buildDataCodewords(bytes, version, ecl);
  const allCodewords = addEccAndInterleave(dataCodewords, version, ecl);

  const size = version * 4 + 17;
  const modules: boolean[][] = Array.from({ length: size }, () => Array<boolean>(size).fill(false));
  const isFunction: boolean[][] = Array.from({ length: size }, () => Array<boolean>(size).fill(false));

  drawFunctionPatterns(version, ecl, modules, isFunction);
  drawCodewords(allCodewords, modules, isFunction);

  let bestMask = 0;
  let minPenalty = Number.MAX_SAFE_INTEGER;
  for (let mask = 0; mask < 8; mask++) {
    applyMask(mask, modules, isFunction);
    drawFormatBits(ecl, mask, modules, isFunction);
    const penalty = getPenaltyScore(modules);
    if (penalty < minPenalty) {
      minPenalty = penalty;
      bestMask = mask;
    }
    applyMask(mask, modules, isFunction);
  }

  applyMask(bestMask, modules, isFunction);
  drawFormatBits(ecl, bestMask, modules, isFunction);

  return { version, size, modules };
}

/**
 * Converts a QR matrix into a compact single-path SVG `d` string with quiet zone offset,
 * merging horizontal dark runs so there are zero anti-aliasing seams between modules.
 */
export function qrMatrixToSvgPath(matrix: QrMatrix, quietZone = 4): {
  viewBoxSize: number;
  pathD: string;
} {
  const { size, modules } = matrix;
  const parts: string[] = [];
  for (let y = 0; y < size; y++) {
    const row = modules[y];
    let x = 0;
    while (x < size) {
      if (!row[x]) {
        x++;
        continue;
      }
      const start = x;
      while (x < size && row[x]) {
        x++;
      }
      const runLen = x - start;
      parts.push(`M${start + quietZone},${y + quietZone}h${runLen}v1h-${runLen}z`);
    }
  }
  return {
    viewBoxSize: size + quietZone * 2,
    pathD: parts.join(''),
  };
}
