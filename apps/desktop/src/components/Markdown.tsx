import { memo, useEffect, useState, type ReactNode } from "react";
import ReactMarkdown, { defaultUrlTransform, type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { mediaUrl, phone } from "../connection";
import { ChatImages } from "./ChatImages";
import { openMemory, useMemory } from "../memory";
import { useGolem } from "../store";
import { Icon } from "./Icon";
import { Lightbox } from "./Lightbox";
import { tr } from "../i18n";

/** Rozdělí Markdown na bloky u prázdných řádků mimo bloky kódu. */
export function splitBlocks(text: string): string[] {
  const out: string[] = [];
  let cur: string[] = [];
  let fence = false;
  for (const line of text.split("\n")) {
    if (/^\s*(```|~~~)/.test(line)) fence = !fence;
    if (!fence && line.trim() === "" && cur.length) {
      out.push(cur.join("\n"));
      cur = [];
      continue;
    }
    cur.push(line);
  }
  if (cur.length) out.push(cur.join("\n"));
  return out;
}

/** Citace vzpomínek `[m:ABC123]` → odkaz na detail v panelu Paměť (mimo bloky kódu). */
export function linkCitations(text: string): string {
  if (!text.includes("[m:")) return text;
  let fence = false;
  return text
    .split("\n")
    .map((line) => {
      if (/^\s*(```|~~~)/.test(line)) fence = !fence;
      if (fence) return line;
      // mimo `inline kód`: liché úseky po rozdělení podle zpětných apostrofů jsou kód
      return line
        .split("`")
        .map((part, i) => (i % 2 ? part : part.replace(/\[m:([0-9A-Za-z]{6})\](?!\()/g, "[m:$1](#m:$1)")))
        .join("`");
    })
    .join("\n");
}

const MEDIA = "golem-media:";
/** Adresa z knihovny médií: jen tvar, který démon sám vytváří. */
const mediaFile = (src: unknown) => (typeof src === "string" && /^golem-media:\d{4}-\d{2}\/[\w-]+\.(png|wav|mp3|mp4)$/.test(src) ? src.slice(MEDIA.length) : null);

/** Obrázek z chatu nebo projektu, který model přečetl: (zkrácená) adresa uloženého obsahu. */
const storedImage = (src: unknown) => (typeof src === "string" && /^b3:[0-9a-f]{12,64}$/.test(src) ? src : null);

function MediaImage({ file, alt }: { file: string; alt: string }) {
  const [open, setOpen] = useState(false);
  const [gone, setGone] = useState(false);
  if (gone) return <span className="text-rock-400">{tr("Obrázek už v knihovně není:")} {alt}</span>;
  return (
    <>
      <button type="button" onClick={() => setOpen(true)} title={tr("Zvětšit")} className="block">
        <img src={mediaUrl(file)} alt={alt} onError={() => setGone(true)} />
      </button>
      {open && <Lightbox item={{ file, prompt: alt }} onClose={() => setOpen(false)} />}
    </>
  );
}

function Code({ text, children }: { text: string; children: React.ReactNode }) {
  const [done, setDone] = useState(false);
  return (
    <div className="group/code relative">
      <pre>{children}</pre>
      <button
        type="button"
        onClick={() =>
          navigator.clipboard.writeText(text).then(() => {
            setDone(true);
            setTimeout(() => setDone(false), 1500);
          })
        }
        aria-label={done ? tr("Zkopírováno") : tr("Kopírovat kód")}
        title={done ? tr("Zkopírováno") : tr("Kopírovat")}
        className="absolute top-1.5 right-1.5 rounded-md bg-rock-800 p-1.5 text-chalk-dim opacity-0 group-hover/code:opacity-100 hover:text-chalk focus-visible:opacity-100"
      >
        <Icon name={done ? "check" : "copy"} size={15} />
      </button>
    </div>
  );
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const plain = (n: any): string => (n?.type === "text" ? n.value : (n?.children ?? []).map(plain).join(""));

/** Citace vzpomínky. Model si ji umí i vymyslet, proto se ověří proti paměti. */
function Cite({ id, children }: { id: string; children: ReactNode }) {
  const open = useGolem((s) => s.link === "open");
  const known = useMemory((s) => s.cites[id]);
  useEffect(() => {
    if (open && !phone) useMemory.getState().checkCite(id);
  }, [id, open]);
  // paměť telefon neukazuje
  if (phone) return <span className="text-rock-400">{children}</span>;
  if (known === false) {
    return (
      <span className="cite-missing" title={tr("Taková vzpomínka v paměti není. Golem si ji vymyslel, nebo už byla smazaná.")}>
        {tr("neověřená vzpomínka")}
      </span>
    );
  }
  return (
    <button type="button" className="cite" onClick={() => openMemory(id)} title={tr("Otevřít vzpomínku v panelu Paměť")}>
      {children}
    </button>
  );
}

const components: Components = {
  img({ src, alt }) {
    const file = mediaFile(src);
    const stored = storedImage(src);
    if (stored) return <ChatImages images={[stored]} size={260} />;
    // knihovna médií do telefonu nechodí, soubor se otevře na počítači
    if (file && phone) return <span className="text-rock-400">{tr("[soubor je na počítači: {0}]", alt || file)}</span>;
    if (file && file.endsWith(".png")) return <MediaImage file={file} alt={alt ?? ""} />;
    if (file?.endsWith(".mp4")) return <video controls preload="metadata" src={mediaUrl(file)} className="max-h-[420px] max-w-full rounded-xl" />;
    if (file) return <audio controls src={mediaUrl(file)} className="w-full max-w-[520px]" />;
    // cizí obrázky se nenačítají (adresa by mohla vynést obsah chatu)
    return <span className="text-rock-400">{tr("[obrázek:")} {alt || String(src ?? "")}]</span>;
  },
  pre({ children, node }) {
    return <Code text={plain(node)}>{children}</Code>;
  },
  a({ href, children, ...rest }) {
    if (href?.startsWith("#m:")) {
      return <Cite id={href.slice(3)}>{children}</Cite>;
    }
    return (
      <a href={href} target="_blank" rel="noreferrer" {...rest}>
        {children}
      </a>
    );
  },
};

const Block = memo(function Block({ text }: { text: string }) {
  return (
    <ReactMarkdown remarkPlugins={[remarkGfm]} components={components} urlTransform={(u) => (mediaFile(u) || storedImage(u) ? u : defaultUrlTransform(u))}>
      {linkCitations(text)}
    </ReactMarkdown>
  );
});

/**
 * Markdown po blocích: při streamování se znovu parsuje jen poslední (rozepsaný) blok,
 * hotové bloky zůstanou memoizované – cena snímku nezávisí na délce odpovědi.
 */
export function Markdown({ text }: { text: string }) {
  return (
    <div className="md">
      {splitBlocks(text).map((b, i) => (
        <Block key={i} text={b} />
      ))}
    </div>
  );
}
