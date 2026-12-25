// Hlas v okně: mikrofon → démon (`/api/voice`) → přepis; odpověď → věty → přehrávání.
// Ozvěnu z reproduktorů odečítá prohlížeč, proto jde Golemovi skočit do řeči.
import { create } from "zustand";
import { voiceUrl } from "./connection";
import type { GolemEvent } from "./items";
import { panel } from "./panels";
import { onServer, useGolem, type View } from "./store";
import { tr } from "./i18n";

export interface VoiceInfo {
  state: "on" | "off" | "missing";
  voices?: { id: string; about: string }[];
  default_voice?: string;
  wake_word?: string;
  barge_in?: boolean;
  push_to_talk?: string | null;
}

/** dictate = přepis do pole zprávy, talk = hovor, hold = zpráva po dobu držení zkratky. */
export type VoiceMode = "off" | "dictate" | "talk" | "hold";

type Command =
  | { do: "stop" | "yes" | "no" | "new_chat" | "read_last" | "sleep" }
  | { do: "open"; view: View }
  | { do: "mode"; mode: string }
  | { do: "persona"; name: string };

interface VoiceState {
  info: VoiceInfo | null;
  mode: VoiceMode;
  /** Mikrofon se teprve zapíná (načítá se model přepisu). */
  opening: boolean;
  muted: boolean;
  /** Uživatel právě mluví. */
  hearing: boolean;
  partial: string;
  /** Věta, kterou Golem právě říká. */
  saying: string;
  speaking: boolean;
  /** Hovor reaguje jen na větu, která začíná oslovením. */
  wakeOnly: boolean;
  /** Sluchátka: ozvěna nevzniká, takže se nepotlačuje a Golem slyší i tiché slovo přes svou řeč. */
  headphones: boolean;
  voice: string | null;
  error: string | null;
  load: () => Promise<void>;
  start: (mode: Exclude<VoiceMode, "off">) => Promise<void>;
  /** Zavře mikrofon a dořečenou větu ještě přepíše. */
  finish: () => void;
  stop: () => void;
  setMuted: (muted: boolean) => void;
  setWakeOnly: (on: boolean) => void;
  setHeadphones: (on: boolean) => void;
  setVoice: (id: string) => void;
  read: (text: string) => void;
  hush: () => void;
}

/** Hlasitost pro vlnu; mimo stav, mění se třicetkrát za sekundu. */
export const levels = { mic: 0, voice: 0 };

/** Jak dlouho po odpovědi nemusí věta začínat oslovením. */
const FOLLOW_UP_MS = 12_000;

let ws: WebSocket | null = null;
let mic: { stream: MediaStream; ctx: AudioContext; node: AudioWorkletNode } | null = null;
let out: { ctx: AudioContext; gain: GainNode; meter: AnalyserNode } | null = null;
let playing = new Set<AudioBufferSourceNode>();
let playUntil = 0;
/** Všechno je dořečeno, čeká se jen na dohrání. */
let allSaid = true;
/** Odpověď v tomto běhu se má číst nahlas. */
let reading = false;
/** V tomto běhu už něco řekl. */
let began = false;
/** Hlavička zvuku, ke které přijde binární rámec. */
let head: { rate: number; text: string } | null = null;
/** Než model odpoví, řekne Golem krátkou hlášku („Hmm.“); po téhle době ticha. */
const FILLER_MS = 250;
let fillerTimer: ReturnType<typeof setTimeout> | undefined;
/** Hláška v tomto běhu a kdy dohraje. */
let filler: { text: string; until: number } | null = null;
/**
 * Hlídání ticha: na hlasovou zprávu se čeká a nic nezní. `since` = poslední zvuk nebo slovo modelu,
 * `said` = kolikrát už Golem ujistil, že pracuje, `hinted` a `read` = už řekl, že přemýšlí nebo čte zadání.
 */
let quiet: { since: number; said: number; hinted: boolean; read: boolean } | null = null;
/** Krátké čekání nic neříká; po téhle době ticha se Golem ozve i na „Slyšíme se.“ */
const QUIET_MS = 2_500;
/** Další ujištění mají čím dál delší rozestupy a pak už Golem mlčí. */
const STILL_MS = [12_000, 25_000, 50_000, 90_000];
let openUntil = 0;
/** Další běh je odpověď na hlas, i když už je mikrofon zavřený (držená zkratka). */
let wantReply = false;
/** Poslední Golemovy věty: když je mikrofon zachytí z reproduktorů, nejsou to slova uživatele. */
let lately: string[] = [];
/** Pořadí spuštění: zavření během zapínání nesmí mikrofon nechat zapnutý. */
let turn = 0;

/** Hlas persony otevřeného (nebo teprve chystaného) chatu, jinak zvolený, jinak výchozí. */
function voiceName(): string | null {
  const { session, persona, personas } = useGolem.getState();
  const id = session ? session.persona?.id : persona;
  const p = personas.find((p) => (id ? p.id === id : !session && p.default));
  return p?.voice ?? useVoice.getState().voice;
}

const send = (v: object) => ws?.readyState === WebSocket.OPEN && ws.send(JSON.stringify(v));

export const useVoice = create<VoiceState>((set, get) => ({
  info: null,
  mode: "off",
  opening: false,
  muted: false,
  hearing: false,
  partial: "",
  saying: "",
  speaking: false,
  wakeOnly: localStorage.getItem("golem.voice.wake") === "1",
  headphones: localStorage.getItem("golem.voice.headphones") === "1",
  voice: localStorage.getItem("golem.voice"),
  error: null,

  load: async () => {
    const info = await panel<VoiceInfo>({ op: "voice" }).catch(() => null);
    set({ info });
    if (info && !info.voices?.some((v) => v.id === get().voice)) set({ voice: null });
  },

  start: async (mode) => {
    if (get().mode !== "off") {
      if (get().mode === mode) return;
      get().stop();
    }
    const mine = ++turn;
    set({ mode, opening: true, error: null, partial: "", hearing: false, muted: false });
    openUntil = Date.now() + FOLLOW_UP_MS;
    try {
      // mikrofon i spojení naráz; co se řekne během načítání modelu, čeká ve frontě
      await Promise.all([openSocket(), openMic()]);
      if (mine !== turn) return;
      send({ op: "listen", voice: voiceName() });
    } catch (e) {
      if (mine !== turn) return;
      get().stop();
      set({ error: micError(e) });
    }
  },

  finish: () => {
    // zkratka puštěná dřív, než se mikrofon stihl zapnout
    if (!mic || ws?.readyState !== WebSocket.OPEN) return get().stop();
    closeMic();
    send({ op: "finish" });
  },

  stop: () => {
    turn++;
    closeMic();
    send({ op: "stop" });
    get().hush();
    set({ mode: "off", opening: false, hearing: false, partial: "" });
  },

  setMuted: (muted) => {
    mic?.stream.getAudioTracks().forEach((t) => (t.enabled = !muted));
    set({ muted, hearing: false, partial: "" });
  },

  setWakeOnly: (wakeOnly) => {
    localStorage.setItem("golem.voice.wake", wakeOnly ? "1" : "0");
    openUntil = 0;
    set({ wakeOnly });
  },

  setHeadphones: (headphones) => {
    localStorage.setItem("golem.voice.headphones", headphones ? "1" : "0");
    set({ headphones });
    if (!mic) return;
    closeMic();
    openMic().then(
      () => get().setMuted(get().muted),
      (e) => {
        get().stop();
        set({ error: micError(e) });
      },
    );
  },

  setVoice: (voice) => {
    localStorage.setItem("golem.voice", voice);
    set({ voice });
  },

  read: (text) => {
    set({ error: null });
    openSocket().then(
      () => {
        silence();
        allSaid = false;
        openOut();
        set({ speaking: true, saying: "" });
        send({ op: "read", text, voice: voiceName() });
      },
      (e) => set({ error: micError(e) }),
    );
  },

  hush: () => {
    reading = false;
    quiet = null;
    send({ op: "hush" });
    silence();
  },
}));

function micError(e: unknown): string {
  const name = (e as DOMException)?.name;
  if (name === "NotAllowedError") return tr("Golem nemá povolený mikrofon. Povol ho v nastavení soukromí Windows a zkus to znovu.");
  if (name === "NotFoundError") return tr("Není připojený žádný mikrofon.");
  if (name === "NotReadableError") return tr("Mikrofon používá jiný program.");
  return e instanceof Error ? e.message : tr("Hlas se nepodařilo spustit.");
}

function openSocket(): Promise<void> {
  if (ws?.readyState === WebSocket.OPEN) return Promise.resolve();
  return new Promise((ok, fail) => {
    const s = new WebSocket(voiceUrl());
    s.binaryType = "arraybuffer";
    ws = s;
    s.onopen = () => ok();
    s.onerror = () => fail(new Error(tr("Démon hlas nepřijal. Běží?")));
    s.onclose = () => {
      if (ws !== s) return;
      ws = null;
      const v = useVoice.getState();
      if (v.mode !== "off") v.stop();
      silence();
    };
    s.onmessage = (e) => (typeof e.data === "string" ? heard(JSON.parse(e.data)) : play(e.data as ArrayBuffer));
  });
}

async function openMic() {
  const mine = turn;
  const stream = await navigator.mediaDevices.getUserMedia({
    // potlačení šumu ukrajuje souhlásky a přepis pak slyší hůř (docs: eval/reports/F9-hlas-prepis.md)
    audio: { echoCancellation: !useVoice.getState().headphones, noiseSuppression: false, autoGainControl: true, channelCount: 1 },
  });
  const ctx = new AudioContext({ sampleRate: 16000 });
  await ctx.audioWorklet.addModule("/mic.js");
  if (mine !== turn) {
    stream.getTracks().forEach((t) => t.stop());
    void ctx.close();
    return;
  }
  const node = new AudioWorkletNode(ctx, "mic", { numberOfOutputs: 0 });
  node.port.onmessage = (e: MessageEvent<{ pcm: ArrayBuffer; level: number }>) => {
    levels.mic = levels.mic * 0.6 + e.data.level * 0.4;
    if (ws?.readyState === WebSocket.OPEN && !useVoice.getState().muted) ws.send(e.data.pcm);
  };
  ctx.createMediaStreamSource(stream).connect(node);
  mic = { stream, ctx, node };
}

function closeMic() {
  if (!mic) return;
  mic.node.port.onmessage = null;
  mic.stream.getTracks().forEach((t) => t.stop());
  void mic.ctx.close();
  mic = null;
  levels.mic = 0;
}

function openOut() {
  if (out) return out;
  const ctx = new AudioContext();
  const gain = ctx.createGain();
  const meter = ctx.createAnalyser();
  meter.fftSize = 512;
  gain.connect(meter);
  meter.connect(ctx.destination);
  out = { ctx, gain, meter };
  return out;
}

/** Hlasitost řeči Golema (čte se při kreslení vlny). */
export function voiceLevel(): number {
  if (!out || !playing.size) return 0;
  const buf = new Float32Array(out.meter.fftSize);
  out.meter.getFloatTimeDomainData(buf);
  return Math.sqrt(buf.reduce((a, x) => a + x * x, 0) / buf.length);
}

function play(pcm: ArrayBuffer) {
  if (!head) return;
  const { rate, text } = head;
  head = null;
  const { ctx, gain } = openOut();
  void ctx.resume();
  const ints = new Int16Array(pcm);
  if (!ints.length) return;
  const buf = ctx.createBuffer(1, ints.length, rate);
  const ch = buf.getChannelData(0);
  for (let i = 0; i < ints.length; i++) ch[i] = ints[i] / 32768;
  const src = ctx.createBufferSource();
  src.buffer = buf;
  src.connect(gain);
  const at = Math.max(ctx.currentTime + 0.02, playUntil);
  playUntil = at + buf.duration + 0.12;
  playing.add(src);
  if (quiet) quiet.since = Date.now() + (playUntil - ctx.currentTime) * 1000;
  // přepis dorazí až chvíli po dohrání
  if (filler?.until === Infinity) filler.until = Date.now() + (playUntil - ctx.currentTime) * 1000 + 3000;
  const show = setTimeout(() => playing.has(src) && useVoice.setState({ saying: text }), (at - ctx.currentTime) * 1000);
  src.onended = () => {
    clearTimeout(show);
    playing.delete(src);
    rest();
  };
  src.start(at);
  useVoice.setState({ speaking: true });
}

/** Přepis věty dorazí až chvíli po dohrání, proto rezerva. */
let ownEnded = 0;
const heardOwnUntil = () => (playing.size ? Infinity : ownEnded + 3000);

/** Golem domluvil: chvíli jde navázat bez oslovení. */
function rest() {
  if (!playing.size) ownEnded = Date.now();
  if (playing.size || !allSaid) return;
  openUntil = Date.now() + FOLLOW_UP_MS;
  useVoice.setState({ speaking: false, saying: "" });
}

function silence() {
  clearTimeout(fillerTimer);
  const stopped = playing;
  if (stopped.size) ownEnded = Date.now();
  playing = new Set();
  for (const s of stopped) {
    s.onended = null;
    s.stop();
  }
  head = null;
  playUntil = 0;
  allSaid = true;
  if (out) out.gain.gain.value = 1;
  useVoice.setState({ speaking: false, saying: "" });
}

interface Heard {
  event: string;
  text?: string;
  error?: string;
  rate?: number;
  filler?: boolean;
  command?: Command | null;
  addressed?: string | null;
  /** Odpověď na žádost o souhlas; null = není jasná. */
  consent?: boolean | null;
}

function heard(m: Heard) {
  const v = useVoice.getState();
  switch (m.event) {
    case "ready":
      if (v.mode !== "off") useVoice.setState({ opening: false });
      break;
    case "speech":
      clearTimeout(fillerTimer);
      useVoice.setState({ hearing: true, partial: "" });
      ahead(m);
      // jen ztišit; umlčí až skutečné slovo, ne zakašlání
      if (v.speaking && v.info?.barge_in !== false && out) out.gain.gain.value = 0.2;
      break;
    case "partial":
      useVoice.setState({ partial: m.text ?? "" });
      ahead(m);
      if (v.speaking && v.info?.barge_in !== false && !v.wakeOnly && !echo(m.text ?? "", 1) && !ownFiller(m)) v.hush();
      break;
    case "text":
      useVoice.setState({ hearing: false, partial: "" });
      if (out) out.gain.gain.value = 1;
      if (m.text?.trim() && !(Date.now() < heardOwnUntil() && (echo(m.text) || ownFiller(m)))) sentence(m.text.trim(), m.command ?? null, m.addressed ?? null, m.consent ?? null);
      break;
    case "closed":
      if (v.mode !== "off" && !mic) useVoice.setState({ mode: "off", opening: false, hearing: false, partial: "" });
      break;
    case "audio":
      head = { rate: m.rate ?? 24000, text: m.text ?? "" };
      lately = [...lately.slice(-5), head.text];
      if (m.filler) filler = { text: head.text, until: Infinity };
      break;
    case "spoken":
      allSaid = true;
      rest();
      break;
    case "error":
      if (v.mode !== "off") v.stop();
      else silence();
      useVoice.setState({ error: m.error ?? tr("Hlas selhal.") });
      break;
  }
}

/** Většina slov zazněla právě od Golema → ozvěna. Přepis komolí koncovky, stačí začátky slov. Kratší hotová věta může být odpověď („ano“), proto `min`. */
function echo(text: string, min = 3): boolean {
  if (!lately.length) return false;
  const own = new Set(words(lately.join(" ")).map((w) => w.slice(0, 4)));
  const said = words(text).map((w) => w.slice(0, 4));
  return said.length >= min && said.filter((w) => own.has(w)).length / said.length >= 0.75;
}

/** Mikrofon zachytil hlášku. Bývá na `echo` moc krátká a přepis ji slyší nepřesně, proto stačí začátky slov. */
function ownFiller(m: Heard): boolean {
  if (!filler || m.command || Date.now() > filler.until) return false;
  const own = words(filler.text).map((w) => w.slice(0, 3));
  const said = words(m.text ?? "");
  return said.length <= own.length + 1 && said.filter((w) => /^[ehmu]+$/.test(w) || own.includes(w.slice(0, 3))).length * 2 >= said.length;
}

/** Co zatím zaznělo, dostane model hned, ať po konci věty čte jen zbytek. */
function ahead(m: Heard) {
  const v = useVoice.getState();
  const g = useGolem.getState();
  if (v.mode !== "talk" && v.mode !== "hold") return;
  const open = !v.wakeOnly || v.mode === "hold" || Date.now() < openUntil;
  if ((m.addressed == null && !open) || m.command || g.approvals.length) return;
  const text = m.text ?? "";
  if (Date.now() < heardOwnUntil() && (echo(text) || (text && ownFiller(m)))) return;
  const said = message(text, m.addressed ?? null);
  // na začátku řeči ještě nic nezaznělo, model si ale může přečíst pokyn k hlasu
  if (said || (m.event === "speech" && !v.speaking)) g.prepare(said);
}

/** Přepis → zpráva: bez oslovení a s velkým písmenem. Příprava i odeslání musí dát stejný text. */
function message(text: string, addressed: string | null): string {
  const said = (addressed || text).trim();
  return said && said[0].toUpperCase() + said.slice(1);
}

function sentence(text: string, command: Command | null, addressed: string | null, consent: boolean | null) {
  const v = useVoice.getState();
  const g = useGolem.getState();
  if (v.mode === "dictate") {
    g.setInsert(text);
    return;
  }
  const session = g.session?.id;
  const busy = !!session && (g.running === session || g.starting === session);
  const approval = g.approvals[0];
  const open = !v.wakeOnly || v.mode === "hold" || Date.now() < openUntil || !!approval;
  if (addressed === null && !open && command?.do !== "stop") return;
  openUntil = Date.now() + FOLLOW_UP_MS;
  if (approval && consent !== null) {
    g.answer(approval.request_id, consent ? "once" : "deny");
    return;
  }
  switch (command?.do) {
    case "stop":
      v.hush();
      if (busy) g.cancel();
      return;
    case "sleep":
      v.stop();
      return;
    case "new_chat":
      v.hush();
      g.newSession();
      return;
    case "read_last": {
      const last = lastAnswer();
      if (last) v.read(last);
      return;
    }
    case "open":
      g.setView(command.view);
      return;
    case "mode":
      if (!busy) g.setMode(command.mode);
      return;
    case "persona": {
      const want = plain(command.name);
      const p = g.personas.find((p) => plain(p.id) === want || plain(p.name) === want || (want.length > 3 && plain(p.name).startsWith(want.slice(0, -1))));
      if (p) {
        g.newSession();
        g.selectPersona(p.id);
        v.read(tr("Nový chat povede {0}.", p.name));
        return;
      }
    }
  }
  if (approval) {
    // co slyšel, ať je poznat, jestli špatně slyší, nebo je slovo, které nebere
    v.read(tr("Slyšel jsem „{0}“. Řekni „ano, povoluji“, nebo „ne“.", text.replace(/[.?!…]+$/, "")));
    return;
  }
  const said = message(text, addressed);
  if (!said) return;
  v.hush();
  g.setView("chat");
  wantReply = true;
  g.send(said, true);
  if (busy) return;
  filler = null;
  began = false;
  quiet = { since: Date.now(), said: 0, hinted: false, read: false };
  fillerTimer = setTimeout(() => {
    if (began || playing.size) return;
    openOut();
    send({ op: "filler", text: said, voice: voiceName() });
  }, FILLER_MS);
}

/** Dlouhé ticho Golem přeruší: řekne, že čte zadání, přemýšlí, nebo že pořád pracuje. */
function breakSilence() {
  const g = useGolem.getState();
  if (!quiet || playing.size) return;
  // mluví uživatel, nebo se čeká na jeho souhlas
  if (useVoice.getState().hearing || g.approvals.length) {
    quiet.since = Date.now();
    return;
  }
  const ms = Date.now() - quiet.since;
  let wait: "think" | "reading" | "still";
  if (g.reading && !quiet.read && ms > QUIET_MS) {
    wait = "reading";
    quiet.read = true;
  } else if (!began && !filler && !quiet.said && !quiet.read && !quiet.hinted && ms > QUIET_MS) {
    wait = "think";
    quiet.hinted = true;
  } else if (ms > STILL_MS[quiet.said]) {
    wait = "still";
    quiet.said++;
  } else return;
  quiet.since = Date.now();
  openOut();
  send({ op: "filler", text: "", wait, voice: voiceName() });
}
setInterval(breakSilence, 500);

const plain = (s: string) =>
  s
    .toLowerCase()
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "");
/** Slova k porovnání; přepis občas slyší češtinu polsky („Wydrž, przemyślim“). */
const words = (s: string) => plain(s).replace(/w/g, "v").replace(/rz/g, "r").split(/[^a-z0-9]+/).filter(Boolean);

function lastAnswer(): string | null {
  const t = useGolem.getState().items.findLast((i) => i.kind === "turn" && i.steps.some((s) => s.kind === "text"));
  if (t?.kind !== "turn") return null;
  return t.steps.map((s) => (s.kind === "text" ? s.text : "")).join("\n\n");
}

const say = (text: string, done = false) => {
  allSaid = false;
  send({ op: "say", text, done, voice: voiceName() });
};

// odpověď na hlasovou zprávu číst, jak přichází
// eslint-disable-next-line @typescript-eslint/no-explicit-any
onServer((m: any) => {
  const v = useVoice.getState();
  const current = useGolem.getState().session?.id;
  if (m.type === "event") {
    const ev: GolemEvent = m.event;
    if (!reading || ev.session_id !== current || (ev.agent_id ?? "main").startsWith("sub:")) return;
    if (ev.kind === "message.assistant.delta") {
      openOut();
      const text = String((ev.payload as { text?: string }).text ?? "");
      began ||= !!text.trim();
      if (quiet) quiet.since = Date.now();
      say(text);
    }
    // konec tahu: poslední větu říct hned, nečekat na uložení chatu
    else if (ev.kind === "model.usage") say("\n");
    // text před nástrojem dořekne hned, na pokračování nečeká
    else if (ev.kind === "tool.call.requested") {
      openOut();
      say(began || filler ? "\n" : tr("Moment, podívám se na to.\n"));
      began = true;
    }
  } else if (m.type === "run_started") {
    reading = m.session_id === current && (v.mode === "talk" || wantReply);
    wantReply = false;
    began = false;
    if (reading) quiet ??= { since: Date.now(), said: 0, hinted: false, read: false };
  } else if (m.type === "error") {
    clearTimeout(fillerTimer);
    quiet = null;
  } else if (m.type === "run_finished") {
    if (reading) say("", true);
    reading = false;
    quiet = null;
  } else if (m.type === "approval_request" && (reading || v.mode === "talk")) {
    say(tr("\n{0} Řekni „ano, povoluji“, nebo „ne“.\n", askAloud(m.tool, m.args, m.reason)), !reading);
  }
});

function askAloud(tool: string, args: Record<string, unknown>, reason: string): string {
  if (tool.startsWith("screen_")) return tr("{0} Smím?", reason);
  const file = typeof args.path === "string" ? args.path.split(/[\\/]/).pop() : null;
  if (tool === "edit" || tool === "write") return tr("Smím změnit soubor {0}?", file ?? "");
  if (tool === "shell") return tr("Smím spustit příkaz, který vidíš na obrazovce?");
  if (tool === "image_generate") return tr("Smím vytvořit obrázek?");
  if (tool === "music_generate") return tr("Smím složit hudbu?");
  if (tool === "sfx_generate") return tr("Smím vytvořit zvuk?");
  if (tool === "tts_speak") return tr("Smím namluvit nahrávku?");
  if (tool === "video_look") return tr("Smím si pustit to video?");
  if (tool === "video_make") return tr("Smím složit video?");
  return tr("Smím provést krok, který vidíš na obrazovce?");
}

