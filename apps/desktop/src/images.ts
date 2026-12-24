import { tr } from "./i18n";
// Obrázky v chatu: příprava před odesláním (zmenšení, PNG/JPG) a adresy uložených obrázků.

/** Delší strana obrázku pro model: víc detailů už odpověď nezlepší, jen zaplní kontext. */
const MAX_SIDE = 1400;
export const MAX_IMAGES = 6;

function dataUrl(blob: Blob): Promise<string> {
  return new Promise((ok, fail) => {
    const r = new FileReader();
    r.onload = () => ok(String(r.result));
    r.onerror = () => fail(r.error);
    r.readAsDataURL(blob);
  });
}

/** Obrázek jako data URL ve formátu, který model přečte. */
export async function prepareImage(file: Blob): Promise<string> {
  const bmp = await createImageBitmap(file).catch(() => {
    throw new Error(tr("Tohle není obrázek, který umím otevřít."));
  });
  const scale = Math.min(1, MAX_SIDE / Math.max(bmp.width, bmp.height));
  const known = file.type === "image/png" || file.type === "image/jpeg";
  if (scale === 1 && known && file.size < 4_000_000) {
    bmp.close();
    return dataUrl(file);
  }
  const canvas = new OffscreenCanvas(Math.max(1, Math.round(bmp.width * scale)), Math.max(1, Math.round(bmp.height * scale)));
  const g = canvas.getContext("2d")!;
  const png = file.type === "image/png";
  if (!png) {
    // JPG nemá průhlednost
    g.fillStyle = "#fff";
    g.fillRect(0, 0, canvas.width, canvas.height);
  }
  g.imageSmoothingQuality = "high";
  g.drawImage(bmp, 0, 0, canvas.width, canvas.height);
  bmp.close();
  return dataUrl(await canvas.convertToBlob(png ? { type: "image/png" } : { type: "image/jpeg", quality: 0.92 }));
}

export const imageFiles = (d: DataTransfer | null): File[] => [...(d?.files ?? [])].filter((f) => f.type.startsWith("image/"));
