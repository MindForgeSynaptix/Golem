import { useMemo } from "react";
import { qr } from "../qr";

export function Qr({ url, label, width = 132 }: { url: string; label: string; width?: number }) {
  const { path, side } = useMemo(() => {
    const rows = qr(url);
    return { path: rows.flatMap((row, y) => row.map((on, x) => (on ? `M${x + 2} ${y + 2}h1v1h-1z` : ""))).join(""), side: rows.length + 4 };
  }, [url]);
  return (
    <figure className="shrink-0" style={{ width }}>
      <svg viewBox={`0 0 ${side} ${side}`} role="img" aria-label={label} className="w-full rounded-lg bg-white" shapeRendering="crispEdges">
        <path d={path} fill="#000" />
      </svg>
      <figcaption className="mt-1 text-center text-[12px] text-rock-400">{label}</figcaption>
    </figure>
  );
}
