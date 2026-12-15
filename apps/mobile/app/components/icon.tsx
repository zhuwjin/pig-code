import {
  Canvas,
  CanvasRenderingContext2D,
  Image,
  Path2D,
  token,
} from "nsh";
import pigIcon from "../../assets/icons/pig.svg";
import { ICON_ELEMENTS } from "../../../../packages/client-core/icon-elements";
import type { IconElement, IconName } from "../../../../packages/client-core/icon-types";

export type { IconName };

function drawElement(cx: CanvasRenderingContext2D, element: IconElement): void {
  if (element.tag === "path") {
    if (element.filled) cx.fill(new Path2D(element.d));
    cx.stroke(new Path2D(element.d));
    return;
  }
  switch (element.tag) {
    case "circle":
      cx.beginPath();
      cx.arc(element.cx, element.cy, element.r, 0, Math.PI * 2);
      break;
    case "ellipse":
      cx.beginPath();
      cx.ellipse(element.cx, element.cy, element.rx, element.ry, 0, 0, Math.PI * 2);
      break;
    case "rect":
      cx.beginPath();
      cx.roundRect(
        element.x,
        element.y,
        element.width,
        element.height,
        element.rx ?? element.ry ?? 0,
      );
      break;
    case "line":
      cx.beginPath();
      cx.moveTo(element.x1, element.y1);
      cx.lineTo(element.x2, element.y2);
      break;
    case "polyline":
    case "polygon": {
      const points = element.points.trim().split(/[\s,]+/).map(Number);
      cx.beginPath();
      cx.moveTo(points[0], points[1]);
      for (let index = 2; index < points.length; index += 2) {
        cx.lineTo(points[index], points[index + 1]);
      }
      if (element.tag === "polygon") cx.closePath();
      break;
    }
  }
  if (element.filled) cx.fill();
  cx.stroke();
}

export function iconSvgMarkup(name: keyof typeof ICON_ELEMENTS): string {
  const elements: readonly IconElement[] = ICON_ELEMENTS[name];
  const body = elements.map((el) => {
    const fill = el.filled ? "currentColor" : "none";
    switch (el.tag) {
      case "path":
        return `<path d="${el.d}" fill="${fill}"/>`;
      case "circle":
        return `<circle cx="${el.cx}" cy="${el.cy}" r="${el.r}" fill="${fill}"/>`;
      case "ellipse":
        return `<ellipse cx="${el.cx}" cy="${el.cy}" rx="${el.rx}" ry="${el.ry}" fill="${fill}"/>`;
      case "rect":
        return `<rect x="${el.x}" y="${el.y}" width="${el.width}" height="${el.height}" rx="${el.rx ?? 0}" ry="${el.ry ?? el.rx ?? 0}" fill="${fill}"/>`;
      case "line":
        return `<line x1="${el.x1}" y1="${el.y1}" x2="${el.x2}" y2="${el.y2}"/>`;
      case "polyline":
        return `<polyline points="${el.points}" fill="${fill}"/>`;
      case "polygon":
        return `<polygon points="${el.points}" fill="${fill}"/>`;
    }
  }).join("");
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${body}</svg>`;
}

export function Icon(props: {
  name: IconName;
  color?: string;
  size?: number;
  class?: string;
  testID?: string;
}) {
  const size = props.size ?? 18;
  if (props.name === "pig") {
    return (
      <Image
        testID={props.testID}
        src={pigIcon}
        accessibilityLabel="Pig Code"
        class={props.class ?? "shrink-0"}
        style={{ objectFit: "contain", width: size, height: size }}
      />
    );
  }
  return (
    <Canvas
      testID={props.testID}
      class={props.class ?? "shrink-0"}
      style={{ pointerEvents: "none", width: size, height: size }}
      draw={(cx, { width }) => {
        const elements = ICON_ELEMENTS[props.name as keyof typeof ICON_ELEMENTS];
        const tint = props.color ?? token("foreground");
        cx.scale(width / 24, width / 24);
        cx.fillStyle = tint;
        cx.strokeStyle = tint;
        cx.lineWidth = 2;
        cx.lineCap = "round";
        cx.lineJoin = "round";
        for (const element of elements) drawElement(cx, element);
      }}
    />
  );
}
