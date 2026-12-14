// Async body. Return JSON. Batch synchronous calls without sleeps.
type Point = [x: number, y: number];
type Rect = [x: number, y: number, width: number, height: number];
type Button = "left" | "middle" | "right";
type Direction = "up" | "down" | "left" | "right";
interface Control { name: string; role: string }
type Filter = Partial<Control> & {contains?: string; focused?: true};
type Selector = string | (Filter & ({name: string} | {role: string} | {contains: string}) & {nth?: number});
interface ImageInfo { image: number; rect: Rect; width: number; height: number }
interface Frame {
  readonly width: number;
  readonly height: number;
  readonly changed: Rect | null;
  pixel(x: number, y: number): number; // 0xRRGGBB
  pixels(rect?: Rect): Uint32Array;
  show(rect?: Rect | null, maxWidth?: number): ImageInfo; // PNG, maxWidth=1024
}
interface WindowInfo { readonly id: string; readonly app: string; readonly title: string }
interface AppWindow extends WindowInfo {
  controls(filter?: string | (Filter & {limit?: number})): {items: Control[]; more: boolean}; // limit 1–100
  focused(): Control | null;
  read(control: Selector): string;
  fill(control: Selector, text: string): this; // Direct edit, up to 64 KiB
  fillSecret(name: string): this; // Granted password field
  click(control: Selector): this;
  press(chord: string): this; // Escape, Enter, Left, Ctrl+S
  type(text: string, target?: Selector): this; // 1–256 printable keys. click(field).type(text, field) waits for focus.
  capture(): Frame; // Local, replaces prior frame
  screenshot(rect?: Rect | null, maxWidth?: number): ImageInfo;
  center(control: Selector): Point;
  // Full-size coordinates after capture() in this script.
  click(x: number, y: number, button?: Button): this;
  drag(x: number, y: number, x2: number, y2: number, button?: Button): this;
  scroll(x: number, y: number, direction: Direction): this;
}
declare const desktop: {
  readonly images: boolean;
  readonly input: Readonly<Record<string, unknown>>;
  windows(): WindowInfo[];
  window(id?: string): AppWindow; // Optional with one window
  waitFor<T>(test: () => T extends PromiseLike<unknown> ? never : T, timeoutMs?: number, intervalMs?: number): Exclude<T, false | 0 | 0n | "" | null | undefined>;
  sleep(ms: number): void; // Pacing only
  help(): string;
};
