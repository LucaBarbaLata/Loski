// Makes docs/images/demo.gif, the README's look at the panel:
//
//   node scripts/readme-gif/make.mjs
//
// Needs Node 22 or newer, Docker, ffmpeg and Chrome (CHROME=its path when it
// isn't found). The cards and artwork come from Loski itself, through the
// readme_panel test; page.html draws them the way Discord does, and Chrome
// takes a picture of each frame.
import { spawn, spawnSync } from "node:child_process";
import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve } from "node:path";
import { covers } from "./covers.mjs";

const FPS = 15, SCALE = 1.25, WIDTH = 640, HEIGHT = 860;
const here = import.meta.dirname, repo = resolve(here, "../..");
const out = process.env.LOSKI_GIF_OUT ?? join(repo, "docs/images/demo.gif");
const work = mkdtempSync(join(tmpdir(), "loski-gif-"));
const run = (program, args) => {
  const { status, stdout, stderr } = spawnSync(program, args, { encoding: "utf8" });
  if (status !== 0) throw new Error(`${program} failed:\n${stdout}\n${stderr}`);
};
const chrome = [
  process.env.CHROME, "C:/Program Files/Google/Chrome/Application/chrome.exe",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/usr/bin/google-chrome", "/usr/bin/chromium",
].find((path) => path && existsSync(path));
if (!chrome) throw new Error("Couldn't find Chrome. Set CHROME to its path.");

// Only the files the page uses, only to this computer.
const TYPES = { ".html": "text/html", ".json": "application/json", ".png": "image/png", ".jpg": "image/jpeg", ".ttf": "font/ttf" };
const server = createServer((request, response) => {
  const path = join(work, "page", decodeURIComponent(request.url.slice(1)));
  if (!path.startsWith(join(work, "page")) || !existsSync(path) || !statSync(path).isFile()) return response.writeHead(404).end();
  response.writeHead(200, { "content-type": TYPES[extname(path)] ?? "application/octet-stream" }).end(readFileSync(path));
});

let browser;
try {
  const page = join(work, "page"), frames = join(work, "frames");
  mkdirSync(page); mkdirSync(frames);
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  browser = spawn(chrome, ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${join(work, "chrome")}`, "--hide-scrollbars", "about:blank"]);
  const devtools = await new Promise((done, fail) => {
    let log = "";
    browser.stderr.on("data", (part) => { log += part; const url = log.match(/ws:\/\/\S+/); if (url) done(url[0]); });
    browser.on("exit", () => fail(new Error(`Chrome stopped:\n${log}`)));
  });
  const targets = await (await fetch(`http://${new URL(devtools).host}/json`)).json();
  const socket = new WebSocket(targets.find((t) => t.type === "page").webSocketDebuggerUrl);
  await new Promise((done) => (socket.onopen = done));
  const waiting = new Map();
  let last = 0;
  socket.onmessage = ({ data }) => { const { id, result, error } = JSON.parse(data); if (id) { const [done, fail] = waiting.get(id); waiting.delete(id); error ? fail(new Error(error.message)) : done(result); } };
  const send = (method, params = {}) => new Promise((done, fail) => { waiting.set(++last, [done, fail]); socket.send(JSON.stringify({ id: last, method, params })); });
  const evaluate = async (expression) => {
    const { result, exceptionDetails } = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  const open = async (file) => {
    await send("Page.navigate", { url: `http://127.0.0.1:${server.address().port}/${file}` });
    while ((await evaluate("location.pathname + document.readyState")) !== `/${file}complete`) await new Promise((r) => setTimeout(r, 50));
  };
  const size = (width, height, deviceScaleFactor) => send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor, mobile: false });
  const picture = async (path) => writeFileSync(path, Buffer.from((await send("Page.captureScreenshot", { format: "png" })).data, "base64"));

  // The covers first: Loski draws its artwork from them.
  await size(640, 640, 1);
  for (const [i, cover] of covers.entries()) {
    writeFileSync(join(page, "cover.html"), `<!doctype html><body style="margin:0">${cover}`);
    await open("cover.html");
    await picture(join(page, `cover-${i + 1}.png`));
  }
  run("docker", ["run", "--rm", "-v", `${repo}:/src`, "-v", `${page}:/out`, "-v", "loski-cargo:/usr/local/cargo/registry",
    "-v", "loski-target:/target", "-e", "CARGO_TARGET_DIR=/target", "-e", "LOSKI_README_OUT=/out", "-w", "/src",
    process.env.LOSKI_DEV_IMAGE ?? "loski-dev", "cargo", "test", "--locked", "readme_panel", "--", "--ignored"]);

  cpSync(join(repo, "assets/icons"), join(page, "icons"), { recursive: true });
  copyFileSync(join(repo, "assets/avatar.png"), join(page, "avatar.png"));
  copyFileSync(join(repo, "assets/fonts/NotoSans.ttf"), join(page, "NotoSans.ttf"));
  copyFileSync(join(here, "page.html"), join(page, "page.html"));
  await size(WIDTH, HEIGHT, SCALE);
  await open("page.html");
  await evaluate("ready");
  const count = Math.round((await evaluate("LENGTH")) * FPS);
  for (let i = 0; i < count; i++) {
    await evaluate(`show(${i / FPS})`);
    await picture(join(frames, `${String(i).padStart(4, "0")}.png`));
  }
  run("ffmpeg", ["-y", "-v", "error", "-framerate", `${FPS}`, "-i", join(frames, "%04d.png"), "-filter_complex",
    "split[a][b];[a]palettegen=stats_mode=full[p];[b][p]paletteuse=dither=sierra2_4a:diff_mode=rectangle", out]);
  if (process.env.LOSKI_GIF_FRAMES) cpSync(frames, process.env.LOSKI_GIF_FRAMES, { recursive: true });
  console.log(`${out}: ${count} frames, ${(statSync(out).size / 1024).toFixed(0)} KB`);
} finally {
  server.close();
  if (browser && browser.exitCode === null) { browser.removeAllListeners("exit"); const gone = new Promise((r) => browser.once("exit", r)); browser.kill(); await gone; }
  rmSync(work, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
}
