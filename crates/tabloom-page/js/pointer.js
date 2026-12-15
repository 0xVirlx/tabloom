// tabloom agent pointer: a cursor, a status chip and a reticle drawn inside the page the agent
// is working on, so whoever is watching the tab sees where it aims, what it clicks, what it
// types and what it is doing ("reading", "scrolling 42%", ...).
//
// It runs in tabloom's isolated world: the shadow root it appends is real DOM and therefore
// visible, while `__tabloomPointer` stays invisible to the page. Re-installed lazily on the
// first call after each navigation, and idempotent within a document.
//
// Ported from Sitegeist's browser/pointer.ts and rebranded for tabloom (ink #0B0E13, paper
// #EDF1F6, accent amber #E9A84B, mint #6FD3C0). Two things Sitegeist did not have: the ref
// badge (which snapshot ref the agent locked onto) and progress inside the chip.
(() => {
  const ID = "tabloom-agent-cursor";
  const VERSION = 5;
  const w = globalThis;
  if (w.__tabloomPointer && w.__tabloomPointer.version === VERSION) return;
  const stale = document.getElementById(ID);
  if (stale) stale.remove();

  // The arrow and the halo fight for the same pixels; Sitegeist's tuned look keeps the halo
  // and lets the arrow appear only while the pointer is actually travelling.
  const ARROW_ON_TRAVEL = true;

  // A custom element, not a div: a page that counts or styles its own `div`s must not find tabloom's
  // host in the tally. The id stays the handle the capture path uses to hide it.
  const root = document.createElement(ID);
  root.id = ID;
  root.setAttribute("data-tabloom", "cursor");
  root.style.cssText =
    "all:initial;position:fixed!important;left:0;top:0;width:0;height:0;margin:0;padding:0;" +
    "border:0;z-index:2147483647!important;pointer-events:none!important;contain:layout style;";
  const shadow = root.attachShadow({ mode: "open" });

  // Contrast, not identity: the amber is fixed, but a light page needs the deep amber and a
  // dark page the bright one, or the glow melts into whatever the site is wearing.
  const luminance = (color) => {
    const channel = (v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
    return 0.2126 * channel(color[0] / 255) + 0.7152 * channel(color[1] / 255) + 0.0722 * channel(color[2] / 255);
  };
  const parseColor = (value) => {
    if (!value) return null;
    const hex = /^#([0-9a-f]{3,8})$/i.exec(value.trim());
    if (hex) {
      const d = hex[1];
      const full = d.length <= 4 ? d.split("").map((c) => c + c).join("") : d;
      return [parseInt(full.slice(0, 2), 16), parseInt(full.slice(2, 4), 16), parseInt(full.slice(4, 6), 16)];
    }
    const rgb = /^rgba?\(([^)]+)\)$/i.exec(value.trim());
    if (rgb) {
      const parts = rgb[1].split(",").map((n) => Number.parseFloat(n));
      if (parts.length >= 3 && parts.every((n) => Number.isFinite(n))) return [parts[0], parts[1], parts[2]];
    }
    return null;
  };
  const bg =
    parseColor(getComputedStyle(document.body ?? document.documentElement).backgroundColor) ??
    parseColor(getComputedStyle(document.documentElement).backgroundColor);
  const darkPage = bg ? luminance(bg) < 0.4 : matchMedia("(prefers-color-scheme: dark)").matches;

  const style = document.createElement("style");
  style.textContent = [
    ":host{--amber:" + (darkPage ? "#E9A84B" : "#B0741A") + ";--amber-soft:" + (darkPage ? "#E9A84B99" : "#B0741A80") + ";",
    "--mint:#6FD3C0;--ink:#0B0E13;--paper:#EDF1F6;}",
    // Position lives in the anchor's transform; the art inside carries scale and rotation.
    // Sharing one transform makes a press drag the art toward the top-left.
    ".anchor{position:fixed;left:0;top:0;pointer-events:none;will-change:transform;",
    "transition:transform 140ms cubic-bezier(.22,.61,.36,1);}",
    ".arrow{position:absolute;left:0;top:0;width:0;height:0;opacity:0;transform-origin:0 0;",
    "transition:transform 240ms cubic-bezier(.22,.61,.36,1),opacity 120ms ease;",
    "filter:drop-shadow(0 0 5px var(--amber-soft)) drop-shadow(0 0 14px var(--amber-soft));}",
    ".arrow svg{position:absolute;left:-1.73px;top:-1.3px;display:block;width:19px;height:26px}",
    ".arrow svg path{fill:var(--amber);stroke:" + (darkPage ? "rgba(255,255,255,.92)" : "rgba(11,14,19,.85)") + ";",
    "stroke-width:1.3;stroke-linejoin:round}",
    // The arrow springs in at its hotspot so it never grows out of the wrong place.
    ".arrow.in{animation:gp-in 240ms cubic-bezier(.2,1.5,.4,1)}",
    "@keyframes gp-in{0%{scale:.35;opacity:.15}100%{scale:1;opacity:1}}",
    ".arrow.travel{opacity:.9}",
    ".arrow.press{animation:gp-press 240ms ease-out}",
    "@keyframes gp-press{0%{scale:1}35%{scale:.82}100%{scale:1}}",
    // Tip: a hard dot exactly on the hotspot. This is the point being clicked; everything
    // else is decoration.
    ".tip{position:absolute;left:-2.5px;top:-2.5px;width:5px;height:5px;border-radius:50%;",
    "background:var(--amber);box-shadow:0 0 0 1.5px rgba(255,255,255,.95),0 0 8px var(--amber-soft);",
    "opacity:0;pointer-events:none;transition:opacity 160ms ease;}",
    ".tip.on{opacity:.95}",
    // Halo: the "the agent is alive here" cue. Breathes while idle, locks mint on an aim.
    ".halo{position:absolute;left:-16px;top:-16px;width:32px;height:32px;border-radius:50%;",
    "border:1.5px solid var(--amber-soft);",
    "background:radial-gradient(circle,transparent 52%,var(--amber-soft) 96%);",
    "opacity:0;pointer-events:none;transform-origin:center;",
    "transition:opacity 200ms ease,transform 260ms cubic-bezier(.22,.61,.36,1),border-color 160ms ease;}",
    ".halo.on{opacity:.66;animation:gp-breathe 3.6s ease-in-out infinite}",
    "@keyframes gp-breathe{0%,100%{scale:.85}50%{scale:1.08}}",
    ".halo.lock{opacity:.9;border-color:var(--mint);animation:none;scale:.8;",
    "background:radial-gradient(circle,transparent 46%,var(--mint) 96%)}",
    ".ping{position:fixed;left:0;top:0;width:32px;height:32px;margin:-16px 0 0 -16px;border-radius:50%;",
    "border:2px solid var(--amber);opacity:0;pointer-events:none;}",
    // Reticle: brackets around the interactive element the pointer is locked onto. Two-tone
    // on purpose: accent strokes over a dark backing, or corners melt into photos.
    ".reticle{position:fixed;left:0;top:0;opacity:0;pointer-events:none;--gp-arm:14px;",
    "filter:drop-shadow(0 0 0.7px rgba(0,0,0,.95)) drop-shadow(0 0 5px var(--amber-soft));",
    "transition:opacity 140ms ease;",
    "background:" +
      "linear-gradient(var(--mint),var(--mint)) 0 0/var(--gp-arm) 2.5px no-repeat," +
      "linear-gradient(var(--mint),var(--mint)) 0 0/2.5px var(--gp-arm) no-repeat," +
      "linear-gradient(var(--mint),var(--mint)) 100% 0/var(--gp-arm) 2.5px no-repeat," +
      "linear-gradient(var(--mint),var(--mint)) 100% 0/2.5px var(--gp-arm) no-repeat," +
      "linear-gradient(var(--mint),var(--mint)) 0 100%/var(--gp-arm) 2.5px no-repeat," +
      "linear-gradient(var(--mint),var(--mint)) 0 100%/2.5px var(--gp-arm) no-repeat," +
      "linear-gradient(var(--mint),var(--mint)) 100% 100%/var(--gp-arm) 2.5px no-repeat," +
      "linear-gradient(var(--mint),var(--mint)) 100% 100%/2.5px var(--gp-arm) no-repeat," +
      "linear-gradient(rgba(0,0,0,.9),rgba(0,0,0,.9)) 0 0/calc(var(--gp-arm) + 4px) 5.5px no-repeat," +
      "linear-gradient(rgba(0,0,0,.9),rgba(0,0,0,.9)) 0 0/5.5px calc(var(--gp-arm) + 4px) no-repeat," +
      "linear-gradient(rgba(0,0,0,.9),rgba(0,0,0,.9)) 100% 0/calc(var(--gp-arm) + 4px) 5.5px no-repeat," +
      "linear-gradient(rgba(0,0,0,.9),rgba(0,0,0,.9)) 100% 0/5.5px calc(var(--gp-arm) + 4px) no-repeat," +
      "linear-gradient(rgba(0,0,0,.9),rgba(0,0,0,.9)) 0 100%/calc(var(--gp-arm) + 4px) 5.5px no-repeat," +
      "linear-gradient(rgba(0,0,0,.9),rgba(0,0,0,.9)) 0 100%/5.5px calc(var(--gp-arm) + 4px) no-repeat," +
      "linear-gradient(rgba(0,0,0,.9),rgba(0,0,0,.9)) 100% 100%/calc(var(--gp-arm) + 4px) 5.5px no-repeat," +
      "linear-gradient(rgba(0,0,0,.9),rgba(0,0,0,.9)) 100% 100%/5.5px calc(var(--gp-arm) + 4px) no-repeat;",
    "background-color:color-mix(in srgb,var(--mint) 14%,transparent);border-radius:4px;}",
    ".reticle.on{opacity:.95}",
    // Ref badge: which snapshot ref the agent locked onto. Sits on the reticle's top edge.
    ".badge{position:absolute;left:-2px;top:0;transform:translateY(-115%);display:flex;gap:5px;",
    "align-items:center;padding:2px 7px;border-radius:6px 6px 6px 0;background:var(--ink);",
    "color:var(--paper);border:1px solid var(--mint);opacity:0;",
    'font:600 11px/1.5 ui-monospace,SFMono-Regular,Menlo,monospace;white-space:nowrap;',
    "box-shadow:0 0 10px var(--amber-soft),0 4px 12px rgba(0,0,0,.35);transition:opacity 140ms ease;}",
    ".badge.on{opacity:1}",
    ".badge .ref{color:var(--mint)}",
    ".badge .name{font-family:system-ui,-apple-system,'Segoe UI',sans-serif;font-weight:500;",
    "max-width:180px;overflow:hidden;text-overflow:ellipsis;opacity:.9}",
    ".ripple{position:fixed;left:0;top:0;width:36px;height:36px;margin:-18px 0 0 -18px;",
    "border-radius:50%;border:2px solid var(--amber);opacity:0;padding:0;",
    "box-shadow:0 0 12px var(--amber-soft),inset 0 0 8px var(--amber-soft);}",
    ".outline{position:fixed;left:0;top:0;border:2px solid var(--amber);border-radius:6px;",
    "opacity:0;padding:0;box-shadow:0 0 10px var(--amber-soft),inset 0 0 10px var(--amber-soft);}",
    ".chip{position:fixed;left:0;top:0;display:flex;align-items:center;gap:7px;padding:6px 12px;",
    "border-radius:999px;background:color-mix(in srgb,var(--ink) 93%,transparent);color:var(--paper);",
    'font:600 13px/1.3 system-ui,-apple-system,"Segoe UI",sans-serif;letter-spacing:.01em;',
    "white-space:nowrap;border:1px solid color-mix(in srgb,var(--amber) 70%,transparent);opacity:0;",
    "box-shadow:0 0 0 1px rgba(0,0,0,.35),0 0 12px var(--amber-soft),0 8px 22px rgba(0,0,0,.34);",
    "transition:opacity 160ms ease,transform 140ms cubic-bezier(.22,.61,.36,1),padding 200ms ease;",
    "backdrop-filter:blur(8px) saturate(1.1);-webkit-backdrop-filter:blur(8px) saturate(1.1);}",
    ".chip.on{opacity:1}",
    ".chip.docked{left:auto;right:14px;top:14px;transform:none}",
    // Idle collapse: the pill shrinks to its dot so it stops covering page chrome.
    ".chip.collapsed{padding:6px 7px}",
    ".chip.collapsed .label{max-width:0;opacity:0;margin-left:-7px}",
    ".chip.collapsed .ico{opacity:.65}",
    ".ico{width:12px;text-align:center;color:var(--amber);flex:none;font-size:12px;line-height:1;",
    "transition:opacity 200ms ease}",
    ".label{display:inline-block;max-width:300px;overflow:hidden;text-overflow:ellipsis;",
    "transition:max-width 220ms cubic-bezier(.22,.61,.36,1),opacity 160ms ease;}",
    ".chip.swap .label{animation:gp-swap 190ms ease-out}",
    "@keyframes gp-swap{0%{opacity:.15;transform:translateY(-3px)}100%{opacity:1;transform:none}}",
    ".dot{width:5px;height:5px;border-radius:50%;background:var(--amber);",
    "box-shadow:0 0 8px var(--amber);flex:none;}",
    ".keycap{position:fixed;left:0;top:0;padding:2px 7px;border-radius:7px;background:var(--ink);",
    "color:var(--paper);border:1px solid color-mix(in srgb,var(--amber) 72%,transparent);opacity:0;",
    "font:600 12px/1.6 ui-monospace,SFMono-Regular,Menlo,monospace;white-space:nowrap;",
    "box-shadow:0 0 10px var(--amber-soft),0 4px 12px rgba(0,0,0,.3);}",
    ".chip.work .dot{animation:gp-pulse 1.1s ease-in-out infinite}",
    "@keyframes gp-pulse{0%,100%{opacity:.5;scale:.85}50%{opacity:1;scale:1.15}}",
    // Corner mark: always there while tabloom holds the tab. Dim until it works.
    // Positioned by transform, not by right/bottom: the host carries `contain: layout`, so it is
    // the containing block for fixed children and a 0x0 one — `right: 14px` would land off-screen.
    ".mark{position:fixed;left:0;top:0;width:26px;height:26px;display:flex;align-items:center;",
    "justify-content:center;border-radius:9px;opacity:0;",
    "background:color-mix(in srgb,var(--ink) 88%,transparent);",
    "border:1px solid color-mix(in srgb,var(--amber) 55%,transparent);",
    "transition:opacity 200ms ease,border-color 200ms ease;backdrop-filter:blur(6px);",
    "box-shadow:0 4px 14px rgba(0,0,0,.3);}",
    ".mark.on{opacity:.38}",
    ".mark.work{opacity:.95;border-color:var(--amber);animation:gp-mark 1.6s ease-in-out infinite}",
    ".mark.wait{opacity:.95;border-color:#60a5fa}",
    ".mark svg{width:13px;height:13px;fill:none;stroke:var(--amber);stroke-width:2.2;stroke-linejoin:round;}",
    ".mark.work svg{fill:var(--amber)}",
    ".mark.wait svg{stroke:#60a5fa;fill:#60a5fa}",
    "@keyframes gp-mark{0%,100%{opacity:.6}50%{opacity:1}}",
    "@media (prefers-reduced-motion: reduce){.arrow,.chip,.halo,.label{transition:none}",
    ".arrow.press{animation:none}.arrow.in{animation:none}.chip.work .dot{animation:none}",
    ".halo.on{animation:none}.chip.swap .label{animation:none}}",
  ].join("");

  const arrow = document.createElement("div");
  arrow.className = "arrow";
  arrow.innerHTML =
    '<svg width="22" height="30" viewBox="0 0 22 30" aria-hidden="true">' +
    '<path d="M2 1.5 L2 24 L7.6 18.4 L11.4 27.4 L15.2 25.7 L11.4 16.8 L19 16.4 Z"/></svg>';
  const halo = document.createElement("div");
  halo.className = "halo";
  const tipEl = document.createElement("div");
  tipEl.className = "tip";
  const arrowAnchor = document.createElement("div");
  arrowAnchor.className = "anchor";
  arrowAnchor.append(arrow, tipEl);
  const haloAnchor = document.createElement("div");
  haloAnchor.className = "anchor";
  haloAnchor.append(halo);
  const ping = document.createElement("div");
  ping.className = "ping";
  const reticle = document.createElement("div");
  reticle.className = "reticle";
  const badge = document.createElement("div");
  badge.className = "badge";
  const badgeRef = document.createElement("span");
  badgeRef.className = "ref";
  const badgeName = document.createElement("span");
  badgeName.className = "name";
  badge.append(badgeRef, badgeName);
  reticle.append(badge);
  const ripple = document.createElement("div");
  ripple.className = "ripple";
  const outline = document.createElement("div");
  outline.className = "outline";
  const keycap = document.createElement("div");
  keycap.className = "keycap";
  const chip = document.createElement("div");
  chip.className = "chip docked";
  const ico = document.createElement("span");
  ico.className = "ico";
  const dot = document.createElement("span");
  dot.className = "dot";
  const label = document.createElement("span");
  label.className = "label";
  chip.append(ico, dot, label);
  // Corner mark: the standing "this tab is driven by tabloom" mark, so a person glancing at the
  // page knows without reading the browser's debugging bar. It never fades with the cursor.
  const mark = document.createElement("div");
  mark.className = "mark";
  mark.title = "Controlado por tabloom";
  mark.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 2.6 21.4 12 12 21.4 2.6 12Z"/></svg>';
  shadow.append(style, haloAnchor, reticle, ping, arrowAnchor, ripple, outline, keycap, chip, mark);
  (document.body ?? document.documentElement).appendChild(root);

  const placeMark = () => {
    mark.style.transform = `translate3d(${innerWidth - 40}px, ${innerHeight - 40}px, 0)`;
  };
  placeMark();
  addEventListener("resize", placeMark);

  let placed = false;
  let statusTimer = 0;
  let idleTimer = 0;
  let collapseTimer = 0;
  let fadeTimer = 0;
  let settleTimer = 0;
  let travelTimer = 0;
  let lastX = -1;
  let lastY = -1;

  // Only real affordances get the reticle, so the lock never fires over plain prose.
  const INTERACTIVE =
    'a[href],button,[role="button"],[role="link"],[role="checkbox"],[role="menuitem"],[role="tab"],' +
    '[role="option"],input,select,textarea,summary,label,[onclick],[tabindex]:not([tabindex="-1"])';

  const place = (x, y) => {
    // Distance-aware travel: long jumps glide and bank toward where they are going, short
    // taps stay snappy, and a resting cursor is always an honest circle.
    let bank = 0;
    let angle = 0;
    let smear = 1;
    let settleMs = 0;
    if (lastX >= 0) {
      const dx = x - lastX;
      const dy = y - lastY;
      const dist = Math.hypot(dx, dy);
      settleMs = dist > 40 ? Math.min(460, 150 + dist * 0.32) : 0;
      const travel = settleMs ? `${settleMs.toFixed(0)}ms` : "";
      arrowAnchor.style.transitionDuration = travel;
      haloAnchor.style.transitionDuration = travel;
      if (settleMs) {
        angle = (Math.atan2(dy, dx) * 180) / Math.PI;
        const rel = (((angle + 135 + 540) % 360) - 180) * 0.35;
        bank = Math.max(-22, Math.min(22, rel));
        smear = 1 + Math.min(0.38, dist / 1500);
      }
    }
    lastX = x;
    lastY = y;
    const at = `translate3d(${x}px, ${y}px, 0)`;
    arrowAnchor.style.transform = at;
    haloAnchor.style.transform = at;
    arrow.style.transform = `rotate(${bank.toFixed(1)}deg)`;
    halo.style.transform = `rotate(${angle.toFixed(1)}deg) scale(${smear.toFixed(3)}, ${(2 - smear).toFixed(3)})`;
    clearTimeout(settleTimer);
    clearTimeout(travelTimer);
    if (settleMs) {
      if (ARROW_ON_TRAVEL) arrow.classList.add("travel");
      travelTimer = window.setTimeout(() => arrow.classList.remove("travel"), settleMs + 30);
      settleTimer = window.setTimeout(() => {
        arrow.style.transform = "rotate(0deg)";
        halo.style.transform = "rotate(0deg) scale(1, 1)";
      }, settleMs + 30);
    }

    // Aiming cue: the ring locks mint and brackets the affordance under the point.
    const under = document.elementFromPoint(x, y);
    const target = under?.closest?.(INTERACTIVE);
    // Frame the painted line the aim point sits in, not the union of a wrapped inline box.
    let box;
    if (target && target !== document.body) {
      const lines = typeof target.getClientRects === "function" ? Array.from(target.getClientRects()) : [];
      const here = lines.find((line) => x >= line.left && x <= line.right && y >= line.top && y <= line.bottom);
      box = here ?? target.getBoundingClientRect();
    }
    if (box && box.width > 6 && box.height > 6 && box.width < innerWidth * 0.92 && box.height < innerHeight * 0.92) {
      const arm = Math.max(5, Math.min(14, Math.min(box.width, box.height) * 0.3));
      reticle.style.setProperty("--gp-arm", `${arm.toFixed(1)}px`);
      reticle.style.transform = `translate3d(${Math.round(box.left - 3)}px, ${Math.round(box.top - 3)}px, 0)`;
      reticle.style.width = `${Math.round(box.width + 6)}px`;
      reticle.style.height = `${Math.round(box.height + 6)}px`;
      reticle.classList.add("on");
      halo.classList.add("lock");
    } else {
      reticle.classList.remove("on");
      badge.classList.remove("on");
      halo.classList.remove("lock");
    }

    // Keep the pill on screen and off the point being clicked: flip it near the viewport edges.
    const chipW = chip.offsetWidth || 140;
    const chipH = chip.offsetHeight || 30;
    const chipX = x + 26 + chipW > innerWidth - 8 ? Math.max(8, x - chipW - 26) : x + 26;
    const chipY = y + 28 + chipH > innerHeight - 8 ? Math.max(8, y - chipH - 24) : y + 28;
    chip.style.transform = `translate3d(${chipX}px, ${chipY}px, 0)`;
    keycap.style.transform = `translate3d(${x + 14}px, ${y - 34}px, 0)`;
    clearTimeout(fadeTimer);
    fadeTimer = window.setTimeout(() => {
      arrow.classList.remove("on", "travel");
      halo.classList.remove("on", "lock");
      tipEl.classList.remove("on");
      reticle.classList.remove("on");
      badge.classList.remove("on");
      placed = false;
    }, 4500);
  };

  w.__tabloomPointer = {
    version: VERSION,
    move(x, y) {
      if (!placed) {
        placed = true;
        arrow.classList.add("on", "in");
        halo.classList.add("on");
        tipEl.classList.add("on");
        chip.classList.remove("docked");
        setTimeout(() => arrow.classList.remove("in"), 300);
      }
      place(x, y);
    },
    click(x, y, button) {
      const p = w.__tabloomPointer;
      p.move(x, y);
      p.status(button === "right" ? "right click" : "click");
      arrow.classList.remove("press");
      void arrow.offsetWidth;
      arrow.classList.add("press");
      // A press that outlives its animation leaves the cursor stuck on the page.
      setTimeout(() => arrow.classList.remove("press"), 260);
      ripple.style.left = `${x}px`;
      ripple.style.top = `${y}px`;
      ripple.animate(
        [{ opacity: 0.85, transform: "scale(0.35)" }, { opacity: 0, transform: "scale(1.15)" }],
        { duration: 420, easing: "cubic-bezier(.2,.7,.3,1)" },
      );
      halo.animate([{ scale: 0.55 }, { scale: 1 }], { duration: 340, easing: "cubic-bezier(.2,1.45,.4,1)" });
      ping.style.left = `${x}px`;
      ping.style.top = `${y}px`;
      ping.animate(
        [{ opacity: 0.95, transform: "scale(0.7)" }, { opacity: 0.55, offset: 0.45 }, { opacity: 0, transform: "scale(2.8)" }],
        { duration: 640, easing: "cubic-bezier(.12,.68,.2,1)" },
      );
      tipEl.animate([{ scale: 1 }, { scale: 2.1, offset: 0.3 }, { scale: 1 }], {
        duration: 420,
        easing: "cubic-bezier(.2,1.4,.4,1)",
      });
      if (reticle.classList.contains("on")) {
        reticle.animate([{ opacity: 1 }, { opacity: 0.55 }, { opacity: 0.9 }], { duration: 420, easing: "ease-out" });
      }
      try {
        const el = document.elementFromPoint(x, y);
        const rect = el ? el.getBoundingClientRect() : null;
        if (rect && rect.width + rect.height > 0) {
          outline.style.transform = `translate3d(${rect.left - 2}px, ${rect.top - 2}px, 0)`;
          outline.style.width = `${Math.max(rect.width, 6)}px`;
          outline.style.height = `${Math.max(rect.height, 6)}px`;
          outline.animate([{ opacity: 0 }, { opacity: 0.9, offset: 0.25 }, { opacity: 0 }], {
            duration: 700,
            easing: "ease-out",
          });
        }
      } catch {
        /* detached DOM mid-click; the ripple already told the story */
      }
    },
    // Which snapshot ref the agent locked onto, printed on the reticle.
    badge(ref, role, name) {
      if (!ref) {
        badge.classList.remove("on");
        return;
      }
      badgeRef.textContent = String(ref);
      const text = [role, name].filter(Boolean).join(" ");
      badgeName.textContent = text ? "· " + text : "";
      if (reticle.classList.contains("on")) badge.classList.add("on");
    },
    key(text) {
      if (!placed) return;
      const raw = String(text);
      const shown =
        raw === "\n" || raw === "Enter"
          ? "⏎"
          : raw === " " || raw === "Space"
            ? "␣"
            : raw.length > 16
              ? `${raw.slice(0, 15)}…`
              : raw;
      keycap.textContent = shown;
      keycap.animate(
        [
          { opacity: 0, offset: 0, transform: `${keycap.style.transform} translateY(4px) scale(.9)` },
          { opacity: 1, offset: 0.22 },
          { opacity: 0.9, offset: 0.6 },
          { opacity: 0, offset: 1, transform: `${keycap.style.transform} translateY(-3px)` },
        ],
        { duration: 820, easing: "cubic-bezier(.2,.7,.3,1)", fill: "none" },
      );
    },
    status(text, sticky, docked) {
      const next = String(text);
      // A glyph per kind of work: the chip reads at a glance without parsing words.
      const glyphs = [
        [/read|extract|inspect|snapshot/i, "◍"],
        [/click|tap|press/i, "◎"],
        [/type|typing|fill|key/i, "⌨"],
        [/scroll/i, "⇅"],
        [/drag|drop|upload/i, "✥"],
        [/script|eval|exec|inject/i, "»"],
        [/nav|open|load|goto/i, "→"],
        [/wait|thinking|idle|settle/i, "◌"],
      ];
      const glyph = (glyphs.find(([pattern]) => pattern.test(next)) ?? [null, "●"])[1];
      if (next !== label.textContent || ico.textContent !== glyph) {
        ico.textContent = glyph;
        label.textContent = next;
        chip.classList.remove("swap");
        void chip.offsetWidth;
        chip.classList.add("swap");
      }
      chip.classList.remove("collapsed");
      chip.classList.add("on", "work");
      // The chip rides with the cursor only while the pointer is actually on screen. A status
      // on its own — thinking, reading, waiting — stays in the corner: never paint a cursor
      // the agent is not using.
      if (docked || !placed) {
        chip.classList.add("docked");
        chip.style.transform = "";
      } else {
        chip.classList.remove("docked");
      }
      clearTimeout(statusTimer);
      clearTimeout(idleTimer);
      clearTimeout(collapseTimer);
      if (sticky) {
        idleTimer = window.setTimeout(() => chip.classList.remove("work", "on"), 90000);
        return;
      }
      statusTimer = window.setTimeout(() => {
        chip.classList.remove("work", "swap");
        chip.classList.add("docked");
        chip.style.transform = "";
      }, 1200);
      collapseTimer = window.setTimeout(() => chip.classList.add("collapsed"), 5200);
      idleTimer = window.setTimeout(() => chip.classList.remove("on", "collapsed"), 26000);
    },
    // Two independent states on the corner mark: an action pulsing (busy, owned by the page
    // tools) and the agent waiting for a person (wait, owned by handoff). A tool call during a
    // handoff must not clear the blue signal, so neither touches the other.
    busy(on) {
      mark.classList.add("on");
      mark.classList.toggle("work", !!on && !mark.classList.contains("wait"));
    },
    mark(state) {
      const next = String(state ?? "idle");
      mark.classList.toggle("on", next !== "hide");
      mark.classList.toggle("wait", next === "waiting");
      if (!mark.classList.contains("wait")) mark.classList.remove("work");
    },
    press(down) {
      arrow.classList.toggle("press", !!down);
    },
    hide() {
      root.style.display = "none";
    },
    show() {
      root.style.display = "";
    },
    remove() {
      clearTimeout(statusTimer);
      clearTimeout(idleTimer);
      clearTimeout(collapseTimer);
      clearTimeout(fadeTimer);
      clearTimeout(settleTimer);
      clearTimeout(travelTimer);
      root.remove();
      delete w.__tabloomPointer;
    },
  };
})();
