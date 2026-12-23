import { useEffect, useId, useRef, useState, type ReactNode } from "react";

export interface MenuItem {
  id: string;
  label: string;
  hint?: string;
  icon?: ReactNode;
  danger?: boolean;
  selected?: boolean;
  onSelect: () => void;
}

/**
 * Tlačítko s nabídkou. `hover` ji otevře i přejetím myší; klávesnice: Enter/šipka otevře,
 * šipky vybírají, Esc zavře.
 */
export function Menu({
  items,
  children,
  label,
  className = "",
  panelClass = "",
  place = "below",
  hover = false,
  title,
  disabled,
  onOpenChange,
}: {
  items: MenuItem[];
  children: ReactNode;
  label?: string;
  className?: string;
  panelClass?: string;
  place?: "below" | "below-end" | "above" | "right";
  hover?: boolean;
  title?: string;
  disabled?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const [open, setOpenState] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const id = useId();
  const setOpen = (v: boolean) => {
    clearTimeout(timer.current);
    setOpenState(v);
    onOpenChange?.(v);
  };

  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("pointerdown", away, true);
    return () => window.removeEventListener("pointerdown", away, true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const focusItem = (step: number | "first" | "last") => {
    const all = Array.from(root.current?.querySelectorAll<HTMLElement>("[role^=menuitem]") ?? []);
    if (!all.length) return;
    const at = all.indexOf(document.activeElement as HTMLElement);
    const next = step === "first" ? 0 : step === "last" ? all.length - 1 : (at + step + all.length) % all.length;
    all[next].focus();
  };

  const where = {
    below: "left-0 top-full mt-1",
    "below-end": "right-0 top-full mt-1",
    above: "left-0 bottom-full mb-1.5",
    right: "left-0 top-full mt-1 min-[760px]:left-full min-[760px]:top-0 min-[760px]:mt-0 min-[760px]:pl-1.5",
  }[place];

  return (
    <div
      ref={root}
      className="relative"
      onPointerEnter={(e) => {
        if (!hover || disabled || e.pointerType !== "mouse") return;
        clearTimeout(timer.current);
        timer.current = setTimeout(() => setOpen(true), 70);
      }}
      onPointerLeave={(e) => {
        if (!hover || e.pointerType !== "mouse") return;
        clearTimeout(timer.current);
        // cesta myši do nabídky smí na okamžik vybočit
        timer.current = setTimeout(() => setOpen(false), 220);
      }}
      onKeyDown={(e) => {
        if (!open) {
          if (e.key === "ArrowDown" || (place === "right" && e.key === "ArrowRight")) {
            e.preventDefault();
            setOpen(true);
            requestAnimationFrame(() => focusItem("first"));
          }
          return;
        }
        if (e.key === "Escape" || (place === "right" && e.key === "ArrowLeft")) {
          e.preventDefault();
          e.stopPropagation();
          setOpen(false);
          button.current?.focus();
        } else if (e.key === "ArrowDown") {
          e.preventDefault();
          focusItem(1);
        } else if (e.key === "ArrowUp") {
          e.preventDefault();
          focusItem(-1);
        } else if (e.key === "Home" || e.key === "End") {
          e.preventDefault();
          focusItem(e.key === "Home" ? "first" : "last");
        } else if (e.key === "Tab") setOpen(false);
      }}
    >
      <button
        ref={button}
        type="button"
        disabled={disabled}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        aria-label={label}
        title={title}
        className={className}
        onClick={(e) => {
          e.stopPropagation();
          // u nabídky na přejetí myší by klik hned po otevření zase zavřel
          setOpen(hover ? true : !open);
          if (e.detail === 0) requestAnimationFrame(() => focusItem("first"));
        }}
      >
        {children}
      </button>
      {open && (
        <div className={`absolute z-40 ${where}`}>
          <div id={id} role="menu" className={`unfold min-w-[210px] rounded-xl border border-rock-600 bg-rock-800 p-1 shadow-2xl shadow-black/50 ${panelClass}`}>
            {items.map((i) => (
              <button
                key={i.id}
                type="button"
                role={i.selected === undefined ? "menuitem" : "menuitemradio"}
                aria-checked={i.selected}
                tabIndex={-1}
                onClick={(e) => {
                  e.stopPropagation();
                  setOpen(false);
                  i.onSelect();
                }}
                className={`flex w-full items-start gap-2.5 rounded-lg px-2.5 py-1.5 text-left hover:bg-rock-700 focus-visible:bg-rock-700 focus-visible:outline-none ${i.danger ? "text-cinnabar" : "text-chalk"}`}
              >
                {i.icon && <span className={`mt-[2px] ${i.danger ? "" : i.selected ? "text-glow" : "text-rock-400"}`}>{i.icon}</span>}
                <span className="min-w-0 flex-1">
                  <span className={`block whitespace-nowrap ${i.selected ? "text-glow" : ""}`}>{i.label}</span>
                  {i.hint && <span className="block text-[12.5px] leading-snug text-rock-400">{i.hint}</span>}
                </span>
              </button>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
