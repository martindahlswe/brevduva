import { fmtNumber, intlLocale, t } from "./i18n.ts";
/**
 * Pictures put into the text of a message or a signature. They are kept as data: URLs while writing (the server turns
 * them into inline cid: parts when the message is built), so they have to stay small: big ones are scaled down here.
 */

export interface PictureLimits {
  /** Longest side in pixels; larger pictures are scaled down. */
  maxEdge: number;
  /** Largest file size after scaling, in bytes. */
  maxBytes: number;
  /** Width the picture is shown at in the message (the file can have more pixels, for sharp screens). */
  showWidth: number;
}
export const MESSAGE_PICTURES: PictureLimits = { maxEdge: 1600, maxBytes: 1_500_000, showWidth: 600 };
export const SIGNATURE_PICTURES: PictureLimits = { maxEdge: 400, maxBytes: 100_000, showWidth: 200 };

const KEEP_AS_IS = /^image\/(png|jpeg|gif|webp)$/;
/** Only pictures carried in the text itself; never addresses that would load something from the internet. */
export const isInlinePicture = (src: string) => /^data:image\/(png|jpeg|gif|webp);base64,/i.test(src);

export interface Picture { src: string; width: number }

const readDataUrl = (b: Blob) => new Promise<string>((resolve, reject) => {
  const r = new FileReader();
  r.onload = () => resolve(String(r.result));
  r.onerror = () => reject(new Error(t("The picture could not be read.")));
  r.readAsDataURL(b);
});
const loadImage = (url: string) => new Promise<HTMLImageElement>((resolve, reject) => {
  const img = new Image();
  img.onload = () => resolve(img);
  img.onerror = () => reject(new Error(t("This file is not a picture Mail can show.")));
  img.src = url;
});
const toBlob = (c: HTMLCanvasElement, type: string, quality?: number) =>
  new Promise<Blob | null>((resolve) => c.toBlob(resolve, type, quality));

const tooBig = (l: PictureLimits) => new Error(t("This picture is too large. Pictures in the text can be at most {size}; attach it instead.", { size: l.maxBytes >= 1_000_000 ? `${(l.maxBytes / 1_000_000).toLocaleString(intlLocale(), { maximumFractionDigits: 1, minimumFractionDigits: 1 })} MB` : `${fmtNumber(Math.round(l.maxBytes / 1000))} KB` }));

/** Read a pasted, dropped or chosen picture, scaling it down (and re-encoding it) when it is larger than the limits allow. */
export async function preparePicture(file: File, l: PictureLimits): Promise<Picture> {
  if (!file.type.startsWith("image/")) throw new Error(t("Only pictures can be put into the text."));
  const url = URL.createObjectURL(file);
  try {
    const img = await loadImage(url);
    const w = img.naturalWidth, h = img.naturalHeight;
    const showWidth = (pixels: number) => Math.max(1, Math.min(pixels, l.showWidth));
    // small enough as it is: keep the file untouched (an animated GIF stays animated)
    if (KEEP_AS_IS.test(file.type) && file.size <= l.maxBytes && Math.max(w, h) <= l.maxEdge) return { src: await readDataUrl(file), width: showWidth(w) };
    const scale = Math.min(1, l.maxEdge / Math.max(w, h));
    const c = document.createElement("canvas");
    c.width = Math.max(1, Math.round(w * scale)); c.height = Math.max(1, Math.round(h * scale));
    const ctx = c.getContext("2d")!;
    // PNG first (keeps transparency, sharp for screenshots); a photo usually needs JPEG to get small, on white
    let blob = file.type === "image/png" || file.type === "image/gif" ? await (async () => { ctx.drawImage(img, 0, 0, c.width, c.height); return toBlob(c, "image/png"); })() : null;
    for (const q of [0.85, 0.7, 0.5]) {
      if (blob && blob.size <= l.maxBytes) break;
      ctx.fillStyle = "#fff"; ctx.fillRect(0, 0, c.width, c.height); ctx.drawImage(img, 0, 0, c.width, c.height);
      blob = await toBlob(c, "image/jpeg", q);
    }
    if (!blob || blob.size > l.maxBytes) throw tooBig(l);
    return { src: await readDataUrl(blob), width: showWidth(c.width) };
  } finally { URL.revokeObjectURL(url); }
}

/** The picture files among pasted or dropped data. */
export const picturesIn = (dt: DataTransfer | null) => Array.from(dt?.files ?? []).filter((f) => f.type.startsWith("image/"));

/** Contact photos: square, at most this many pixels a side, JPEG. */
export const CONTACT_PHOTO_EDGE = 512;

/** A chosen picture file, loaded so it can be cropped. The caller revokes `url` when done. */
export async function openPicture(file: File): Promise<{ img: HTMLImageElement; url: string }> {
  if (!file.type.startsWith("image/")) throw new Error(t("Choose a picture (PNG, JPEG, GIF or WebP)."));
  const url = URL.createObjectURL(file);
  try { return { img: await loadImage(url), url }; } catch (e) { URL.revokeObjectURL(url); throw e; }
}

/**
 * A square part of a picture as a contact photo: `x`, `y` and `size` in the picture's own pixels; scaled down to at most
 * CONTACT_PHOTO_EDGE a side and made a JPEG (on white, for transparent pictures), as a data: URL.
 */
export async function squarePhoto(img: HTMLImageElement, x: number, y: number, size: number): Promise<string> {
  const edge = Math.max(1, Math.min(CONTACT_PHOTO_EDGE, Math.round(size)));
  const c = document.createElement("canvas");
  c.width = edge; c.height = edge;
  const ctx = c.getContext("2d")!;
  ctx.fillStyle = "#fff"; ctx.fillRect(0, 0, edge, edge);
  ctx.imageSmoothingQuality = "high";
  ctx.drawImage(img, x, y, size, size, 0, 0, edge, edge);
  // a photo of 512 by 512 is well under the 512 KB a card's photo may have; less quality if it is not
  for (const q of [0.85, 0.7, 0.5]) {
    const blob = await toBlob(c, "image/jpeg", q);
    if (blob && blob.size <= 400_000) return readDataUrl(blob);
  }
  throw new Error(t("This picture could not be made small enough."));
}
