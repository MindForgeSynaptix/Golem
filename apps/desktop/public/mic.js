// Mikrofon → PCM s16le po 32 ms. Běží ve vlákně zvuku (AudioWorklet), kontext má 16 kHz.
class Mic extends AudioWorkletProcessor {
  constructor() {
    super();
    this.buf = new Int16Array(512);
    this.n = 0;
    this.sum = 0;
  }
  process(inputs) {
    const ch = inputs[0]?.[0];
    if (!ch) return true;
    for (const x of ch) {
      const s = Math.max(-1, Math.min(1, x));
      this.buf[this.n++] = s * 32767;
      this.sum += s * s;
      if (this.n === this.buf.length) {
        const pcm = this.buf.slice().buffer;
        this.port.postMessage({ pcm, level: Math.sqrt(this.sum / this.n) }, [pcm]);
        this.n = 0;
        this.sum = 0;
      }
    }
    return true;
  }
}
registerProcessor("mic", Mic);
