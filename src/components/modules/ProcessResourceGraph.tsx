import { useEffect, useMemo, useRef, useState } from "react";
import { useAppearance } from "../../hooks/useAppearance";
import { lineSegments, nearestPoint, type PlotPoint } from "../../lib/processIntelligence";

const timeOf = new Intl.DateTimeFormat("ru", { hour: "2-digit", minute: "2-digit", second: "2-digit" });

export function ProcessResourceGraph({ points, label, describe, percent = false, onPick }: {
  points: PlotPoint[];
  label: string;
  describe: (value: number | null) => string;
  percent?: boolean;
  onPick?: (at: number) => void;
}) {
  useAppearance();
  const theme = document.documentElement.dataset.auroraTheme;
  const canvas = useRef<HTMLCanvasElement>(null);
  const [zoom, setZoom] = useState(1);
  const [center, setCenter] = useState<number>();
  const [pickedAt, setPickedAt] = useState<number>();
  const [hoverAt, setHoverAt] = useState<number>();
  const firstAt = points[0]?.at ?? 0;
  const lastAt = points[points.length - 1]?.at ?? firstAt;
  const widthAt = (lastAt - firstAt) / zoom;
  const startAt = Math.max(firstAt, Math.min(lastAt - widthAt, (center ?? lastAt) - widthAt / 2));
  const visible = useMemo(() => zoom === 1 ? points : points.filter(point => point.at >= startAt && point.at <= startAt + widthAt),
    [points, startAt, widthAt, zoom]);
  const shown = visible[nearestPoint(visible, hoverAt ?? pickedAt ?? lastAt)];
  const minAt = visible[0]?.at ?? 0;
  const maxAt = visible[visible.length - 1]?.at ?? minAt;
  const marker = shown ? (shown.at - minAt) / Math.max(1, maxAt - minAt) * 100 : null;
  useEffect(() => {
    const element = canvas.current;
    if (!element) return;
    const target = element;
    const ctx = target.getContext("2d");
    if (!ctx) return;
    const context = ctx;
    function draw() {
      const width = target.clientWidth;
      const height = target.clientHeight;
      if (!width || !height) return;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      target.width = Math.round(width * dpr);
      target.height = Math.round(height * dpr);
      context.scale(dpr, dpr);
      const maximum = percent ? 100 : Math.max(1, ...visible.map(({ value }) => value ?? 0));
      const x = (at: number) => 4 + (at - minAt) / Math.max(1, maxAt - minAt) * (width - 8);
      const y = (value: number) => height - 11 - value / maximum * (height - 24);
      const colors = getComputedStyle(target);
      context.strokeStyle = colors.getPropertyValue("--aurora-divider").trim();
      context.lineWidth = 1;
      for (let row = 0; row <= 4; row++) {
        const heightAt = y(maximum * row / 4);
        context.beginPath();
        context.moveTo(2, heightAt);
        context.lineTo(width - 2, heightAt);
        context.stroke();
      }
      context.strokeStyle = colors.getPropertyValue("--aurora-chart-a").trim();
      context.fillStyle = context.strokeStyle;
      context.lineWidth = 1.7;
      for (const segment of lineSegments(visible)) {
        const first = segment[0];
        context.beginPath();
        if (segment.length === 1) {
          context.arc(x(first.at), y(first.value), 2.4, 0, Math.PI * 2);
          context.fill();
        } else {
          context.moveTo(x(first.at), y(first.value));
          for (const point of segment.slice(1)) context.lineTo(x(point.at), y(point.value));
          context.stroke();
        }
      }
      context.fillStyle = colors.getPropertyValue("--aurora-chart-b").trim();
      for (const point of visible) {
        if (point.marker) context.fillRect(x(point.at) - 1, 1, 3, 5);
      }
    }
    const observer = new ResizeObserver(draw);
    observer.observe(target);
    draw();
    return () => observer.disconnect();
  }, [visible, percent, minAt, maxAt, theme]);
  function eventTime(clientX: number) {
    const bounds = canvas.current?.getBoundingClientRect();
    if (!bounds || !visible.length) return;
    const index = nearestPoint(visible, minAt + (maxAt - minAt) * (clientX - bounds.left - 4) / Math.max(1, bounds.width - 8));
    return visible[index]?.at;
  }
  function choose(at: number | undefined) {
    if (at === undefined) return;
    setPickedAt(at);
    onPick?.(at);
  }
  return <figure className="pi-graph">
    <figcaption className="pi-chart-caption">
      <span>{label}</span>
      <span className="process-segment" role="group" aria-label="Масштаб графика">
        {[1, 2, 4].map(level => <button key={level} type="button" aria-pressed={zoom === level} disabled={points.length < 4}
          onClick={() => { setCenter(shown?.at); setZoom(level); }}>{level}×</button>)}
      </span>
    </figcaption>
    <div className="pi-plot">
      <canvas ref={canvas} aria-hidden="true" tabIndex={-1}
        onPointerMove={event => setHoverAt(eventTime(event.clientX))}
        onPointerLeave={() => setHoverAt(undefined)} onClick={event => choose(eventTime(event.clientX))} />
      {marker !== null && <span className="pi-plot-marker" style={{ left: marker + "%" }} />}
    </div>
    {visible.length ? <>
      <div className="pi-chart-caption"><span>{timeOf.format(minAt)}</span><span>{timeOf.format(maxAt)}</span></div>
      <output>{shown ? <>{timeOf.format(shown.at)} · <strong>{describe(shown.value)}</strong>{shown.note && " · " + shown.note}</> : "Н/Д"}</output>
      <input type="range" min={0} max={Math.max(1, visible.length - 1)} disabled={visible.length <= 1}
        aria-label={"Точка графика · " + label} value={Math.max(0, nearestPoint(visible, shown?.at ?? 0))} onChange={event => choose(visible[Number(event.target.value)]?.at)} />
    </> : <p className="pi-muted">Пока нет снимков за выбранный интервал.</p>}
  </figure>;
}
