import { Accessor, List, Text, View, computed, signal } from "nsh";

const LINE_HEIGHT = 24;
const MAX_HEIGHT = 320;
const CHARACTER_WIDTH = 7.2;

type ReasoningLine = { id: string; text: string };

function textUnits(text: string): number {
  let width = 0;
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code === 9) width += 4;
    else width += code > 0xff ? 2 : 1;
  }
  return width;
}

function estimateShortHeight(lines: readonly ReasoningLine[], width: number): number {
  if (lines.length * LINE_HEIGHT >= MAX_HEIGHT) return MAX_HEIGHT;
  const columns = Math.max(1, Math.floor(Math.max(1, width - 12) / CHARACTER_WIDTH));
  let total = 0;
  for (let i = 0; i < lines.length; i += 1) {
    total += Math.max(1, Math.ceil(textUnits(lines[i].text) / columns)) * LINE_HEIGHT;
    if (total >= MAX_HEIGHT) return MAX_HEIGHT;
  }
  return Math.max(LINE_HEIGHT, total);
}

/**
 * Native virtualized reasoning body backed by NSH's official recycling `<List>`.
 * Avoids JS scroll-loop roundtrips so fast scrollbar drags stay populated without
 * blank flashes, while incrementally splitting only newly appended streaming tails.
 */
export function ReasoningView(props: { text: Accessor<string>; accessibilityLabel: string }) {
  const viewportWidth = signal(0);
  const measuredHeight = signal<number | null>(null);

  let cachedText = "";
  let cachedLastLineStart = 0;
  let cachedRows: ReasoningLine[] = [];

  const rows = computed<ReasoningLine[]>(() => {
    const text = props.text();
    if (
      cachedRows.length > 0
      && text.length >= cachedText.length
      && text.startsWith(cachedText)
    ) {
      if (text.length === cachedText.length) return cachedRows;
      const tailLines = text.slice(cachedLastLineStart).split("\n");
      const next = cachedRows.slice();
      const lastIndex = next.length - 1;
      next[lastIndex] = { id: `r-${lastIndex}`, text: tailLines[0] };
      for (let i = 1; i < tailLines.length; i += 1) {
        const index = lastIndex + i;
        next.push({ id: `r-${index}`, text: tailLines[i] });
      }
      const lastNl = text.lastIndexOf("\n");
      cachedLastLineStart = lastNl >= 0 ? lastNl + 1 : 0;
      cachedText = text;
      cachedRows = next;
      return next;
    }
    const split = text.split("\n");
    const next = new Array<ReasoningLine>(split.length);
    for (let index = 0; index < split.length; index += 1) {
      next[index] = { id: `r-${index}`, text: split[index] };
    }
    const lastNl = text.lastIndexOf("\n");
    cachedLastLineStart = lastNl >= 0 ? lastNl + 1 : 0;
    cachedText = text;
    cachedRows = next;
    return next;
  });

  const height = () => {
    const list = rows();
    if (list.length * LINE_HEIGHT >= MAX_HEIGHT) return MAX_HEIGHT;
    const measured = measuredHeight();
    if (measured !== null) return Math.max(LINE_HEIGHT, Math.min(measured, MAX_HEIGHT));
    return estimateShortHeight(list, viewportWidth() || 600);
  };

  return (
    <View
      selectable
      class="w-full"
      style={{ height: height() }}
      onLayout={({ bounds }) => {
        if (Math.abs(bounds.size.width - viewportWidth()) > 1) {
          viewportWidth.set(bounds.size.width);
          measuredHeight.set(null);
        }
      }}
    >
      <List
        testID="reasoning-view"
        each={rows()}
        keyExtractor={(row) => row.id}
        estimatedItemSize={LINE_HEIGHT}
        class="h-full w-full"
        contentClass="pr-3"
        scrollbar
        bounces={false}
        accessibilityLabel={props.accessibilityLabel}
        onScroll={(event) => {
          if (rows().length * LINE_HEIGHT >= MAX_HEIGHT) return;
          const next = Math.ceil(event.contentSize.height);
          if (next > 0 && measuredHeight() !== next) measuredHeight.set(next);
        }}
      >
        {(row) => (
          <Text class="w-full text-sm leading-6 text-muted-foreground" style={{ userSelect: "text" }}>
            {row().text || " "}
          </Text>
        )}
      </List>
    </View>
  );
}
