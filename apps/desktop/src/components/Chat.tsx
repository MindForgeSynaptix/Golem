import { useEffect, useRef } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useGolem } from "../store";
import type { Item } from "../items";
import { ItemView } from "./Turn";

/** Místo, kde by začala větev za touhle položkou. */
const nextAt = (next: Item | undefined) => (next?.kind === "user" ? next.at : undefined);

/** Virtualizovaný seznam: vykresluje jen viditelné položky (dlouhé relace bez sekání). */
export function Chat() {
  const items = useGolem((s) => s.items);
  const parent = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const v = useVirtualizer({
    count: items.length,
    getScrollElement: () => parent.current,
    estimateSize: () => 120,
    overscan: 6,
    getItemKey: (i) => items[i].id,
  });

  // drží se konce, dokud uživatel neodroluje nahoru
  useEffect(() => {
    if (stick.current && items.length) v.scrollToIndex(items.length - 1, { align: "end" });
  }, [items, v]);
  // pole zprávy se zvětšilo (hlas, delší text) → konec chatu zůstane vidět
  useEffect(() => {
    const el = parent.current;
    if (!el) return;
    const o = new ResizeObserver(() => stick.current && (el.scrollTop = el.scrollHeight));
    o.observe(el);
    return () => o.disconnect();
  }, []);

  return (
    <div
      ref={parent}
      className="min-h-0 flex-1 overflow-y-auto"
      onScroll={(e) => {
        const el = e.currentTarget;
        stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
      }}
    >
      <div className="relative mx-auto w-full max-w-[860px]" style={{ height: v.getTotalSize() }}>
        {v.getVirtualItems().map((row) => (
          <div
            key={row.key}
            data-index={row.index}
            ref={v.measureElement}
            className="absolute left-0 w-full px-4 py-2.5 min-[760px]:px-6"
            style={{ transform: `translateY(${row.start}px)` }}
          >
            <ItemView item={items[row.index]} nextAt={nextAt(items[row.index + 1])} />
          </div>
        ))}
      </div>
    </div>
  );
}
