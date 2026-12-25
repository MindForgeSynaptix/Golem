// QR kód pro krátké odkazy a párování telefonu (nejvýš 106 bajtů): verze 5, úroveň oprav L, maska 0. Víc Golem nepotřebuje.
const SIZE = 37;
const DATA = 108;
const EC = 26;
const FORMAT = 0x77c4; // L, maska 0

function codewords(text: string): number[] {
  const bytes = new TextEncoder().encode(text);
  if (bytes.length > 106) throw new Error("odkaz je na QR kód moc dlouhý");
  const bits: number[] = [];
  const put = (v: number, n: number) => {
    for (let i = n - 1; i >= 0; i--) bits.push((v >> i) & 1);
  };
  put(4, 4);
  put(bytes.length, 8);
  bytes.forEach((b) => put(b, 8));
  put(0, Math.min(4, DATA * 8 - bits.length));
  while (bits.length % 8) bits.push(0);
  const data: number[] = [];
  for (let i = 0; i < bits.length; i += 8) data.push(parseInt(bits.slice(i, i + 8).join(""), 2));
  for (let pad = 0xec; data.length < DATA; pad ^= 0xec ^ 0x11) data.push(pad);

  const mul = (a: number, b: number) => {
    let r = 0;
    for (let i = 7; i >= 0; i--) r = (r << 1) ^ ((r >> 7) * 0x11d) ^ (((b >> i) & 1) * a);
    return r;
  };
  const gen: number[] = Array(EC).fill(0);
  gen[EC - 1] = 1;
  for (let i = 0, root = 1; i < EC; i++, root = mul(root, 2)) for (let j = 0; j < EC; j++) gen[j] = mul(gen[j], root) ^ (gen[j + 1] ?? 0);
  const rest: number[] = Array(EC).fill(0);
  for (const b of data) {
    const f = b ^ rest.shift()!;
    rest.push(0);
    gen.forEach((g, i) => (rest[i] ^= mul(g, f)));
  }
  return [...data, ...rest];
}

/** Řádky čtverečků, `true` = tmavý. */
export function qr(text: string): boolean[][] {
  const dark: (boolean | undefined)[][] = Array.from({ length: SIZE }, () => Array(SIZE).fill(undefined));
  const set = (x: number, y: number, v: boolean) => {
    if (x >= 0 && y >= 0 && x < SIZE && y < SIZE) dark[y][x] = v;
  };
  for (let i = 0; i < SIZE; i++) {
    set(6, i, i % 2 === 0);
    set(i, 6, i % 2 === 0);
  }
  const ring = (cx: number, cy: number, r: number, light: number[]) => {
    for (let dy = -r; dy <= r; dy++) for (let dx = -r; dx <= r; dx++) set(cx + dx, cy + dy, !light.includes(Math.max(Math.abs(dx), Math.abs(dy))));
  };
  ring(3, 3, 4, [2, 4]);
  ring(SIZE - 4, 3, 4, [2, 4]);
  ring(3, SIZE - 4, 4, [2, 4]);
  ring(SIZE - 7, SIZE - 7, 2, [1]);
  const bit = (i: number) => ((FORMAT >> i) & 1) === 1;
  for (let i = 0; i < 15; i++) {
    if (i < 6) set(8, i, bit(i));
    else if (i < 8) set(8, i + 1, bit(i));
    else if (i === 8) set(7, 8, bit(i));
    else set(14 - i, 8, bit(i));
    if (i < 8) set(SIZE - 1 - i, 8, bit(i));
    else set(8, SIZE - 15 + i, bit(i));
  }
  set(8, SIZE - 8, true);

  const words = codewords(text);
  let n = 0;
  for (let right = SIZE - 1, up = true; right > 0; right -= 2, up = !up) {
    if (right === 6) right = 5;
    for (let i = 0; i < SIZE; i++) {
      const y = up ? SIZE - 1 - i : i;
      for (const x of [right, right - 1]) {
        if (dark[y][x] !== undefined) continue;
        const v = n < words.length * 8 && ((words[n >> 3] >> (7 - (n & 7))) & 1) === 1;
        n++;
        dark[y][x] = v !== ((x + y) % 2 === 0);
      }
    }
  }
  return dark as boolean[][];
}
