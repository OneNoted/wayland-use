((host, pixels, input, images) => {
  "use strict";
  const call = request => JSON.parse(host(JSON.stringify(request)));
  function text(value, usage) {
    if (typeof value !== "string") throw TypeError("Expected " + usage);
    return value;
  }
  function sleep(ms) {
    if (!Number.isFinite(ms) || ms < 0) throw TypeError("sleep takes milliseconds");
    call({ sleep: ms });
  }
  function waitFor(test, timeout = 2000, every) {
    let interval = every === undefined ? 4 : every;
    if (!Number.isFinite(timeout) || timeout < 0 || !Number.isFinite(interval) || interval < 1)
      throw Error("waitFor needs a nonnegative timeout and a positive interval in milliseconds");
    const end = Date.now() + timeout;
    for (;;) {
      const match = test();
      if (match && typeof match.then === "function") throw Error("waitFor takes a synchronous predicate");
      if (match) return match;
      if (Date.now() >= end) throw Error("waitFor timed out");
      sleep(Math.max(0, Math.min(interval, end - Date.now())));
      if (every === undefined) interval = Math.min(20, interval * 2);
    }
  }

  const Buffer = Uint32Array;
  const handles = new Map();
  function window(id) {
    const info = call({ open: id === undefined ? "" : text(id, "a window ID from desktop.windows()") });
    if (handles.has(info.id)) return handles.get(info.id);
    const send = command => call({ window: [info.id, command] });
    const act = command => { send(command); return app; };
    let latest;
    function capture() {
      const { width, height, changed } = send("capture");
      const check = () => {
        if (latest !== frame) throw Error("Frame expired. Use the most recent capture for this window.");
      };
      const frame = Object.freeze({
        width, height, changed,
        pixel(x, y) { check(); return send({ pixel: [x, y] }); },
        pixels(rect = [0, 0, width, height]) {
          check();
          return pixels(JSON.stringify([info.id, rect]), Buffer);
        },
        show(rect = null, maxWidth = 1024) { check(); return send({ show: [rect, maxWidth] }); }
      });
      return latest = frame;
    }
    const app = Object.freeze({
      ...info,
      get title() {
        const current = call("windows").find(w => w.id === info.id);
        if (!current) throw Error("Granted window is unavailable");
        return current.title;
      },
      controls: (filter = {}) => send({ controls: filter }),
      focused: () => app.controls({ focused: true, limit: 1 }).items[0] ?? null,
      read: selector => send({ read: selector }),
      fill: (selector, value) => act({ fill: [selector, text(value, "fill(control, text)")] }),
      fillSecret: name => act({ secret: text(name, "a granted secret name") }),
      click(target, y, button = "left") {
        if (arguments.length === 1 && typeof target !== "number") return act({ activate: target });
        if (!Number.isInteger(target) || !Number.isInteger(y))
          throw Error("Use click(name), click({ role, name }) or click(x, y, button?)");
        return act({ click: [[target, y], button] });
      },
      press: chord => act({ press: text(chord, 'press("Enter") or press("Ctrl+A")') }),
      type(value, into) {
        text(value, "type(text, target?)");
        return into === undefined ? act({ type: value }) : act({ typeInto: [value, into] });
      },
      drag: (x, y, x2, y2, button = "left") => act({ drag: [[x, y], [x2, y2], button] }),
      scroll: (x, y, direction) => act({ scroll: [[x, y], direction] }),
      center(selector) {
        if (!latest) capture();
        return send({ center: selector });
      },
      capture,
      screenshot: (rect, maxWidth) => capture().show(rect, maxWidth)
    });
    handles.set(info.id, app);
    return app;
  }

  globalThis.desktop = Object.freeze({
    input: Object.freeze(input), images,
    windows: () => call("windows"), window, sleep, waitFor, help: () => call("help")
  });
})
