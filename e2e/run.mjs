/** Uses the installed app the way a person would, on notes of its own, and takes screenshots along the way. */
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as wait } from "node:timers/promises";
import { chromium } from "playwright-core";
import { startServer, startUpdates } from "./server.mjs";

const exe = process.env.NOTENEST_EXE;
assert(exe, "NOTENEST_EXE must point at the installed app");
const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });
let data = mkdtempSync(join(tmpdir(), "notenest-"));
/** Opened by the policy that windows.yml sets. */
const PORT = 9333;
const DAY = 86_400_000;
/** Stands in for Kashy: its data, and a file where its program would be, which there is only once the test makes it. */
const kashy = { folder: mkdtempSync(join(tmpdir(), "notenest-kashy-")) };
kashy.exe = join(kashy.folder, "kashy.exe");
const server = await startServer();
const updates = await startUpdates(process.env.TEST_CERTIFICATE, process.env.NOTENEST_NEXT_SETUP);

/** What the desktop and the app's processes look like, for when its window can't be reached. */
function diagnose(app, stderr) {
  const file = join(out, "desktop.png");
  const { stdout } = spawnSync("pwsh", ["-NoProfile", "-Command", `
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $image = [System.Drawing.Bitmap]::new($b.Width, $b.Height)
    [System.Drawing.Graphics]::FromImage($image).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $image.Save('${file}')
    Get-CimInstance Win32_Process | Where-Object Name -match 'notenest' | Format-List Name, ProcessId, CommandLine
    Get-NetTCPConnection -LocalPort ${PORT} -ErrorAction SilentlyContinue | Format-Table LocalAddress, State, OwningProcess
    Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = (Get-Date).AddMinutes(-5) } -ErrorAction SilentlyContinue | Where-Object Message -match 'notenest' | Format-List Message
  `], { encoding: "utf8" });
  console.error("exit code:", app?.exitCode, "\nstderr:", stderr, "\n", stdout);
}

async function launch(...args) {
  const app = spawnApp(args);
  return { app, ...(await connect(app)) };
}

const environment = () => ({
  ...process.env, KASHY_DATA_DIR: kashy.folder, KASHY_EXE: kashy.exe, NOTENEST_TEST_SERVER: server.url, NOTENEST_TEST_UPDATES: updates.url,
  ...(data && { NOTENEST_DATA_DIR: data, WEBVIEW2_USER_DATA_FOLDER: join(data, "webview") }),
});
const spawnApp = (args) => spawn(exe, args, { env: environment() });

/** What the taskbar runs for New Note while the app is already open. */
const chooseNewNote = () => assert.equal(spawnSync(exe, ["--new-note"], { env: environment(), timeout: 15_000 }).status, 0, "the second start hands over and ends");

/** Reaches the window of the app that is running, whoever started it. */
async function connect(app) {
  let stderr = "";
  app?.stderr.on("data", (d) => { stderr += d; });
  let refused;
  const exited = new Promise((resolve) => app?.once("exit", resolve));
  let browser;
  for (let tries = 0; !browser; tries++) {
    browser = await chromium.connectOverCDP(`http://127.0.0.1:${PORT}`).catch((e) => { refused = e; return null; });
    if (!browser && (tries >= 120 || (app && app.exitCode !== null))) {
      diagnose(app, stderr);
      throw new Error("the app's window never came up", { cause: refused });
    }
    if (!browser) await wait(500);
  }
  const context = browser.contexts()[0];
  const page = context.pages()[0] ?? await context.waitForEvent("page", { timeout: 30_000 });
  page.setDefaultTimeout(10_000);
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  await page.locator(".side").waitFor();
  return { browser, page, errors, exited };
}

/** Closes from the title bar, so what was just typed has to be saved on the way out. */
async function quit({ page, exited, browser, errors }) {
  await page.getByRole("button", { name: "Close", exact: true }).click().catch(() => {});
  assert.equal(await Promise.race([exited, wait(15_000, "still running")]), 0, "closing the window quits");
  await browser.close().catch(() => {});
  assert.deepEqual(errors, [], "no errors in the window");
}

const line = (text, rest = {}) => ({ text, ...rest });
const doc = (...blocks) => JSON.stringify({ v: 1, blocks });
const circle = (x, y, r) => Array.from({ length: 25 }, (_, i) => [x + r * Math.cos((i * Math.PI) / 12), y + r * Math.sin((i * Math.PI) / 12)]).flat();

function seed() {
  const db = new DatabaseSync(join(data, "notes.db"));
  const now = Date.now();
  const uid = () => crypto.randomUUID().replaceAll("-", "");
  for (const [id, name] of [[2, "Work"], [3, "Recipes"], [4, "Travel"]]) db.prepare("INSERT INTO folders (id, name, uid) VALUES (?, ?, ?)").run(id, name, uid());
  for (const [id, name] of [[1, "Ideas"], [2, "Family"]]) db.prepare("INSERT INTO labels (id, name, uid) VALUES (?, ?, ?)").run(id, name, uid());
  const add = (body, { folder = 1, days = 0, color = 0, pinned = 0, deleted = null, labels = [], rich = null } = {}) => {
    const at = now - days * DAY;
    const { lastInsertRowid: id } = db.prepare("INSERT INTO notes (folderId, body, doc, createdAt, updatedAt, changedAt, pinned, color, deletedAt, uid) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
      .run(folder, body, rich, at, at, at, pinned, color, deleted === null ? null : now - deleted * DAY, uid());
    for (const l of labels) db.prepare("INSERT INTO note_labels (noteId, labelId) VALUES (?, ?)").run(id, l);
  };
  add("Weekend trip\nPack\n☑ Tent\n☐ Torch\n☐ Water filter\nCosts\nItem | Cost\nGas | $62\nCampsite | $40\nDrawing\nBook at www.example.com before Friday", {
    folder: 4, pinned: 1, color: 5, labels: [2],
    rich: doc(line("Weekend trip"), line("Pack", { style: "heading" }), line("Tent", { check: true }), line("Torch", { check: false }), line("Water filter", { check: false, colors: [[0, 5, 1]] }),
      line("Costs", { style: "heading" }), { type: "table", rows: [["Item", "Cost"], ["Gas", "$62"], ["Campsite", "$40"]] },
      { type: "drawing", aspect: 0.45, strokes: [{ tool: "pen", color: "accent", width: 0.01, points: circle(0.3, 0.22, 0.12) }, { tool: "marker", color: "red", width: 0.045, points: [0.5, 0.3, 0.6, 0.12, 0.72, 0.3] }] },
      line("Book at www.example.com before Friday")),
  });
  add("Standup notes\nShip the installer\nAsk about icons", { folder: 2, color: 6, labels: [1] });
  add("မနက်စာ စာရင်း\nမုန့်ဟင်းခါး\nလက်ဖက်ရည်", { folder: 3, days: 1, color: 3 });
  add("Mango salad\nGreen mango, lime, fish sauce", { folder: 3, days: 3, color: 4 });
  add("Gift ideas for Mia\nBooks", { days: 12, color: 8, labels: [1, 2], rich: doc(line("Gift ideas for Mia", { colors: [[0, 10, 4]] }), line("Books")) });
  add("Old draft", { days: 5, deleted: 4 });
  db.close();
}

const storedBody = (id) => {
  const db = new DatabaseSync(join(data, "notes.db"), { readOnly: true });
  const { body } = db.prepare("SELECT body FROM notes WHERE id = ?").get(Number(id));
  db.close();
  return body;
};

/** One digit at a time, once the boxes from the step before have cleared. */
const typePin = async (page, pin) => {
  await wait(400);
  await page.keyboard.type(pin, { delay: 60 });
};

let step = 0;
const shot = async (page, name) => {
  await wait(250);
  await page.screenshot({ path: join(out, `${String(++step).padStart(2, "0")}-${name}.png`) });
};
/** Waits for something that happens outside the window. */
const until = async (what, test) => {
  for (let tries = 0; tries < 60; tries++) {
    if (test()) return;
    await wait(250);
  }
  throw new Error(`never happened: ${what}`);
};
const check = (name) => console.log("ok  ", name);

let recoveryKey = "";

/** The menu itself can't be opened from a test, so this checks what Windows was given to make it. */
async function newNoteTask() {
  const folder = join(process.env.APPDATA, "Microsoft", "Windows", "Recent", "CustomDestinations");
  const holds = (bytes, text) => bytes.includes(Buffer.from(text, "utf16le"));
  await until("the New Note task", () => {
    try {
      return readdirSync(folder).map((name) => readFileSync(join(folder, name))).some((bytes) => holds(bytes, "--new-note") && holds(bytes, "New Note"));
    } catch {
      return false;
    }
  });
  const { stdout } = spawnSync("pwsh", ["-NoProfile", "-Command", `
    $programs = (New-Object -ComObject Shell.Application).Namespace([Environment]::GetFolderPath('Programs'))
    $programs.ParseName('Notenest.lnk').ExtendedProperty('System.AppUserModel.ID')
  `], { encoding: "utf8" });
  assert.equal(stdout.trim(), "com.aungheinmin.notenest");
  check("Windows has the New Note task, and the installed shortcut has the app ID it is filed under");
}

async function findInNote(page) {
  const bar = {
    box: page.locator(".fb input"), count: page.locator(".fb .fc"), marks: page.locator(".ed .fd"), current: page.locator(".ed .fd.cur"),
  };
  const says = (text) => bar.count.filter({ hasText: text }).waitFor();
  const pack = page.locator(".ed .ln", { hasText: "Pack" });
  await page.keyboard.press("Control+f");
  await page.keyboard.type("cost");
  await says("1 of 2");
  assert.equal(await bar.current.textContent(), "Cost");
  await page.keyboard.press("Enter");
  await says("2 of 2");
  await page.locator(".tbl td.fd.cur").waitFor();
  await shot(page, "find-in-table");
  await page.keyboard.press("F3");
  await says("1 of 2");
  await page.keyboard.press("Shift+Enter");
  await says("2 of 2");
  await page.keyboard.press("F3");

  await pack.click();
  await page.keyboard.press("End");
  await page.keyboard.type(" cost");
  await says("2 of 3");
  assert.equal(await bar.box.inputValue(), "cost");
  await until("the edit to be saved", () => storedBody("1").includes("Pack cost"));
  await shot(page, "find-while-editing");
  await page.keyboard.press("Control+z");
  await says("1 of 2");
  assert.equal(await pack.textContent(), "Pack");
  await page.keyboard.press("Escape");
  await bar.box.waitFor({ state: "detached" });
  assert.equal(await bar.marks.count(), 0);
  check("find in note marks text and table cells, steps, and stays on while the note is edited");

  const screen = await page.context().newCDPSession(page);
  await screen.send("Emulation.setDeviceMetricsOverride", { width: 400, height: 640, deviceScaleFactor: 1, mobile: false });
  await page.locator(".app.w-sm").waitFor();
  await page.locator(".card", { hasText: "Weekend trip" }).click();
  await page.locator(".eh").getByRole("button", { name: "Find in note" }).click();
  await page.keyboard.type("zzz");
  await says("No matches");
  await shot(page, "find-narrow");
  assert(await page.locator(".eh, .fb").evaluateAll((all) => all.every((x) => x.scrollWidth <= x.clientWidth)), "both bars fit a narrow window");
  await page.locator(".fb").getByRole("button", { name: "Close search" }).click();
  await screen.send("Emulation.clearDeviceMetricsOverride");
  await screen.detach();
  await page.locator(".app:not(.w-sm)").waitFor();
  check("find in note fits a narrow window");
}

/** What Notenest left for Kashy, oldest first. */
const inbox = () => {
  const folder = join(kashy.folder, "inbox");
  return existsSync(folder) ? readdirSync(folder).filter((name) => name.endsWith(".json")).sort().map((name) => JSON.parse(readFileSync(join(folder, name), "utf8"))) : [];
};

/** Kashy's database as version 0.2.0 makes it, once it has taken in the payment `hotel` and got another from a phone. */
function seedKashy(hotel) {
  const db = new DatabaseSync(join(kashy.folder, "kashy.db"));
  db.exec(`
    PRAGMA journal_mode = WAL;
    CREATE TABLE wallets (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, emoji TEXT NOT NULL, currency TEXT NOT NULL, uid TEXT NOT NULL UNIQUE, changedAt INTEGER NOT NULL);
    CREATE TABLE entries (id INTEGER PRIMARY KEY AUTOINCREMENT, walletId INTEGER NOT NULL REFERENCES wallets(id) ON DELETE CASCADE, type TEXT NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL,
      timestamp INTEGER NOT NULL, history TEXT NOT NULL DEFAULT '[]', deletedAt INTEGER, uid TEXT NOT NULL UNIQUE, changedAt INTEGER NOT NULL, noteUid TEXT NOT NULL DEFAULT '', noteTitle TEXT NOT NULL DEFAULT '');
    CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    INSERT INTO wallets VALUES (1, 'Cash', '💵', 'MMK', 'default', 0), (2, 'Bank', '🏦', 'MMK', 'bank', 1), (3, 'Dollars', '💲', 'USD', 'dollars', 1);
    PRAGMA user_version = 2;`);
  const add = db.prepare("INSERT INTO entries (walletId, type, amount, note, timestamp, uid, changedAt, noteUid, noteTitle) VALUES (1, 'OUT', ?, ?, ?, ?, 1, ?, ?)");
  add.run(hotel.amount, hotel.name, hotel.timestamp, hotel.uid, hotel.noteUid, hotel.noteTitle);
  add.run(1_000_000, "Tea", hotel.timestamp + 1, "tea", hotel.noteUid, hotel.noteTitle);
  db.close();
}

async function budget(page) {
  const ed = page.locator(".ed");
  const bar = page.locator(".bbar");
  const dialog = page.locator("dialog");
  const button = (name) => page.getByRole("button", { name, exact: true });
  const toast = (text) => page.locator(".toast", { hasText: text }).waitFor();
  const lines = () => ed.locator(".ln").allTextContents();
  const amount = dialog.locator(".amt");
  await page.keyboard.press("Control+n");
  await page.keyboard.type("Bagan trip");
  await page.keyboard.press("Enter");
  await button("Checklist").click();
  await page.keyboard.type("Hotel");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Food");
  await button("Budget").click();
  await dialog.getByText("Track spending with Kashy").waitFor();
  await shot(page, "get-kashy");
  await dialog.getByRole("button", { name: "Not now" }).click();
  assert.deepEqual(await lines(), ["Bagan trip", "Hotel", "Food"]);
  check("without Kashy the budget button says what it is for");

  writeFileSync(kashy.exe, "");
  await button("Budget").click();
  await amount.waitFor();
  await page.keyboard.type("300000");
  assert.equal(await amount.inputValue(), "300,000");
  await shot(page, "budget");
  await page.keyboard.press("Enter");
  await bar.getByText("300,000 left").waitFor();
  assert.deepEqual(await lines(), ["Bagan trip", "Budget: 300,000", "Hotel", "Food"]);
  assert.equal(await button("Budget").getAttribute("aria-pressed"), "true");
  assert.equal(inbox().length, 0);
  check("a budget writes its line under the title and shows what is left");

  await button("Hotel: Add expense").click();
  assert.equal(await dialog.getByPlaceholder("What was it for?").inputValue(), "Hotel");
  await amount.fill("80000");
  await shot(page, "add-expense");
  await page.keyboard.press("Enter");
  await toast("Saved in Kashy");
  await bar.getByText("220,000 left").waitFor();
  await button("Hotel: 80,000").waitFor();
  assert.deepEqual(await ed.locator(".ln.ck.on").allTextContents(), ["Hotel"]);
  const [hotel] = inbox();
  assert.deepEqual([hotel.v, hotel.op, hotel.name, hotel.amount, hotel.noteTitle, hotel.walletUid], [1, "save", "Hotel", 8_000_000, "Bagan trip", "default"]);
  check("an expense goes to Kashy's inbox, ticks its item and counts at once, though this Kashy can't start");

  seedKashy(hotel);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await bar.getByText("210,000 left").waitFor();
  await ed.getByText("Food").click();
  await button("Add expense").click();
  assert.equal(await dialog.getByPlaceholder("What was it for?").inputValue(), "Food");
  await dialog.locator(".dd").click();
  await shot(page, "wallets");
  assert.deepEqual(await page.getByRole("menuitemradio").allTextContents(), ["Cash", "Bank"]);
  await page.getByRole("menuitemradio", { name: "Bank" }).click();
  await amount.fill("250,000");
  await dialog.getByRole("button", { name: "Save" }).click();
  await bar.getByText("40,000 over budget").waitFor();
  assert.equal(inbox().at(-1).walletUid, "bank");
  await shot(page, "over-budget");
  check("payments in Kashy's database and in its inbox add up, each once");

  await bar.getByText("over budget").click();
  assert.deepEqual(await dialog.locator(".pr span").allTextContents(), ["Hotel", "Tea", "Food"]);
  await shot(page, "payments");
  await dialog.locator(".pr", { hasText: "Hotel" }).click();
  await dialog.getByPlaceholder("What was it for?").fill("Inn");
  await dialog.getByRole("button", { name: "Save" }).click();
  await toast("Updated in Kashy");
  await button("Inn: 80,000").waitFor();
  assert.deepEqual(await lines(), ["Bagan trip", "Budget: 300,000", "Inn", "Food"]);
  await page.keyboard.press("Control+z");
  assert.deepEqual(await lines(), ["Bagan trip", "Budget: 300,000", "Hotel", "Food"]);
  await page.keyboard.press("Control+y");
  await button("Food: 250,000").click();
  await dialog.getByRole("button", { name: "Delete" }).click();
  await toast("Moved to Recently deleted in Kashy");
  await bar.getByText("210,000 left").waitFor();
  assert.deepEqual(await ed.locator(".ln.ck.on").allTextContents(), ["Inn", "Food"]);
  check("renaming a payment renames its item, and deleting one leaves the text alone");

  const screen = await page.context().newCDPSession(page);
  for (const [width, name] of [[400, "narrow"], [660, "middle"]]) {
    await screen.send("Emulation.setDeviceMetricsOverride", { width, height: 640, deviceScaleFactor: 1, mobile: false });
    await page.locator(width < 640 ? ".app.w-sm" : ".app.w-md").waitFor();
    await shot(page, `budget-${name}`);
    assert(await page.locator(".eh, .bbar, .bbar .t").evaluateAll((all) => all.every((x) => x.scrollWidth <= x.clientWidth)), `the toolbar and the bar fit a ${name} window`);
  }
  await screen.send("Emulation.clearDeviceMetricsOverride");
  await screen.detach();
  await page.locator(".app:not(.w-sm, .w-md)").waitFor();

  await ed.getByText("Bagan trip").click();
  await page.keyboard.press("End");
  await page.keyboard.type(" 2");
  await page.locator(".card", { hasText: "Weekend trip" }).click();
  await until("the note's new name", () => inbox().at(-1).op === "title" && inbox().at(-1).noteTitle === "Bagan trip 2");
  await page.locator(".card", { hasText: "Bagan trip" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Delete" }).click();
  await toast("Its 2 payments stay in Kashy.");
  assert(inbox().filter((o) => o.op === "delete").length === 1, "deleting a note deletes nothing in Kashy");
  check("Kashy gets the note's new name, and deleting the note leaves its payments");
}

/** The first backup with a locked note: Google's permission, the PIN, then a recovery key shown once. */
async function backUp(page) {
  const setting = (name) => page.locator(".set").getByRole("button", { name });
  const dialog = page.locator("dialog");
  await page.locator(".row", { hasText: "Settings" }).click();
  await setting("Back up now").click();
  await dialog.getByText("Make a recovery key").waitFor({ timeout: 60_000 });
  await dialog.getByRole("button", { name: "Continue" }).click();
  await page.locator(".pin").waitFor();
  await typePin(page, "2468");
  await dialog.locator(".key").waitFor();
  recoveryKey = await dialog.locator(".key").textContent();
  assert.match(recoveryKey, /^([0-9A-HJKMNP-TV-Z]{4}-){5}[0-9A-HJKMNP-TV-Z]{4}$/);
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await shot(page, "recovery-key");
  await dialog.getByRole("button", { name: "Copy" }).click();
  await dialog.getByRole("button", { name: "Copied" }).waitFor();
  await dialog.getByRole("button", { name: "I’ve saved it" }).click();
  await page.locator(".toast", { hasText: "Backed up to Google Drive" }).waitFor();
  await page.getByText("Last backup just now").waitFor();
  await shot(page, "backed-up");

  const open = server.backup("notes-backup.json.gz").notes;
  const [locked] = server.backup("locked-backup.json.gz").notes;
  assert(open.some((n) => n.body.startsWith("Shopping")) && open.every((n) => !n.locked && !n.body.includes("Mango")));
  assert(locked.locked && locked.body.startsWith("sealed1:"));
  assert.equal(server.backup("vault-key.json").format, 2);
  const texts = server.myDrive();
  assert(texts["Notes/Travel/Weekend trip.txt"]?.startsWith("Weekend trip\nPack") && texts["Notes/Locked notes - read me.txt"]);
  assert(!Object.entries(texts).some(([path, text]) => `${path}${text}`.includes("Mango")));
  check("Back up now asks Google and the PIN, shows a recovery key once, and keeps the locked note sealed in Drive");

  await setting("Back up now").click();
  await page.locator(".toast", { hasText: "Already up to date" }).waitFor();
  assert(await setting("Back up locked notes only").isDisabled());
  check("a second backup finds nothing to upload");
}

/** Takes an update the way a person would, and finds everything still there in the new version. */
async function takeUpdate() {
  if (!process.env.NOTENEST_NEXT_SETUP) return console.log("skip the update: this run has no newer version to install");
  // Where a person's notes are. The installer opens the new version without any of the test's settings.
  data = null;
  const old = await launch();
  const { page } = old;
  await page.keyboard.press("Control+n");
  await page.keyboard.type("Written before the update");
  await page.locator(".card", { hasText: "Written before" }).waitFor();
  await page.locator(".row", { hasText: "Settings" }).click();
  await page.getByRole("button", { name: "Check for updates" }).click();
  await page.locator(".toast", { hasText: "You have the latest version" }).waitFor();
  updates.release("99.0.0");
  await page.getByRole("button", { name: "Check for updates" }).click();
  await page.locator(".row", { hasText: "Update to 99.0.0" }).click();
  await shot(page, "update-ready");
  await page.locator("dialog").getByRole("button", { name: "Update now" }).click();
  const ended = await Promise.race([old.exited, wait(60_000, "still running")]);
  if (ended !== 0) {
    await shot(page, "update-stuck");
    console.error("the window says:", await page.locator("dialog, .toast").allTextContents(), old.errors);
    diagnose(old.app, "");
  }
  assert.equal(ended, 0, "the app makes way for the installer");
  await old.browser.close().catch(() => {});
  const { browser, page: next } = await connect(null);
  await next.locator(".ed").getByText("Written before the update").waitFor().catch(async (e) => { await shot(next, "after-the-update-failed"); throw e; });
  await next.locator(".row", { hasText: "Settings" }).click();
  await next.getByText("Version 99.0.0").waitFor();
  await next.getByText("Version 99.0.0").scrollIntoViewIfNeeded();
  await shot(next, "after-the-update");
  await browser.close().catch(() => {});
  check("an update downloads, installs and opens again as the new version, with the notes still there");
}

/** Another PC with nothing on it, signed in to the same Google account but without sync. */
async function restoreElsewhere() {
  data = mkdtempSync(join(tmpdir(), "notenest-second-"));
  server.state.access = null;
  const second = await launch();
  const { page } = second;
  const setting = (name) => page.locator(".set").getByRole("button", { name });
  const dialog = page.locator("dialog");
  try {
    await page.locator(".row", { hasText: "Settings" }).click();
    await setting("Sign in with Google").click();
    await page.locator(".set").getByText("mia@example.com").waitFor({ timeout: 60_000 });
    await setting("Restore from Drive").click();
    await dialog.getByRole("button", { name: "Merge" }).click();
    await dialog.getByText("Enter your recovery key").waitFor({ timeout: 60_000 });
    await page.keyboard.type(recoveryKey.slice(0, -1) + (recoveryKey.endsWith("0") ? "1" : "0"));
    await page.keyboard.press("Enter");
    await dialog.getByText("doesn’t match").waitFor();
    assert.equal(await dialog.locator(".err").evaluate((e) => getComputedStyle(e).color), "rgb(196, 43, 46)");
    await shot(page, "recovery-key-wrong");
    await dialog.getByRole("textbox").fill(recoveryKey.toLowerCase().replaceAll("-", " "));
    await page.keyboard.press("Enter");
    await page.locator(".pin").getByText("Enter a new PIN").waitFor();
    await typePin(page, "1357");
    await typePin(page, "1357");
    await page.locator("dialog", { hasText: "Windows Hello isn’t set up" }).getByRole("button", { name: "Close" }).click();
    await page.locator(".toast", { hasText: "Restored" }).waitFor();
    await page.locator(".row", { hasText: "All Notes" }).click();
    await page.locator(".card", { hasText: "Weekend trip" }).click();
    await page.locator(".tbl").waitFor();
    await shot(page, "restored-on-another-pc");
    assert.equal(await page.locator(".card", { hasText: "Mango salad" }).count(), 0);
    await page.keyboard.press("Control+Shift+L");
    await page.locator(".pin").waitFor();
    await typePin(page, "1357");
    await page.locator(".card", { hasText: "Mango salad" }).click();
    await page.locator(".ed").getByText("fish sauce, chili").waitFor();
    await quit(second);
    check("another PC restores everything, and opens the locked note with the recovery key and its own PIN");
  } catch (e) {
    await page.screenshot({ path: join(out, "failed-second.png") }).catch(() => {});
    console.error("second window errors:", second.errors);
    second.app.kill();
    throw e;
  }
}

async function signInAndSync(page) {
  const row = (name) => page.locator(".row", { hasText: name });
  const setting = (name) => page.locator(".set").getByRole("button", { name });
  const card = (name) => page.locator(".card", { hasText: name });
  assert.equal(await row("Priority sync").count(), 0);
  await row("Settings").click();
  for (const name of ["Back up now", "Back up locked notes only", "Restore from Drive", "New recovery key", "Reset locked-notes key"]) {
    assert(await setting(name).isDisabled(), `${name} is off while signed out`);
  }
  assert.equal(await page.getByText("Automatic Drive backup").count(), 0);
  await setting("Reset locked-notes key").scrollIntoViewIfNeeded();
  await shot(page, "drive-signed-out");
  check("everything about Google Drive is off while signed out");

  await row("Settings").click();
  await setting("Sign in with Google").click();
  await page.locator(".set").getByText("mia@example.com").waitFor({ timeout: 60_000 });
  assert.equal(server.state.requests.length, 0);
  await shot(page, "signed-in");
  await setting("Request access").click();
  await page.getByText("Request sent").waitFor({ timeout: 60_000 });
  assert.equal(server.state.browserVisits, 2);
  await shot(page, "sync-requested");
  check("signing in with Google through the browser, and asking for sync");

  server.state.access = "approved";
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await row("Priority sync").waitFor();
  await until("the first sync", () => server.note("Shopping") && server.note("Weekend trip"));
  await page.locator(".set").getByText("Last synced: just now").waitFor();
  assert.equal(server.note("Mango salad"), undefined);
  assert(server.state.requests.every((r) => !JSON.stringify(r).includes("sealed1") && !JSON.stringify(r).includes("chili")));
  await shot(page, "sync-on");
  check("sync starts once approved, and the locked note never leaves the PC");

  await row("All Notes").click();
  await card("Standup notes").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Add to Priority sync" }).click();
  await row("Priority sync1").click();
  await card("Standup notes").waitFor();
  await page.keyboard.press("F5");
  await until("the priority mark", () => server.note("Standup notes")?.priority === true);
  await shot(page, "priority-sync");
  check("Priority sync");

  await card("Standup notes").click();
  server.change(server.note("Standup notes"), { body: "Standup notes\nMoved to Friday", doc: null });
  await page.keyboard.press("F5");
  await page.locator(".ed").getByText("Moved to Friday").waitFor();
  check("a note changed on another device updates while it is open");

  await page.locator(".ed").getByText("Moved to Friday").click();
  server.change(server.note("Standup notes"), { body: "Standup notes\nMoved to Monday", doc: null });
  await page.keyboard.press("End");
  await page.keyboard.type(", at ten");
  await page.keyboard.press("F5");
  await until("both texts to be kept", () => [...server.state.notes.values()].filter((v) => /^Standup notes\nMoved to (Monday|Friday, at ten)$/.test(v.item.body)).length === 2);
  check("when both change the same note, both texts are kept");

  await backUp(page);

  await page.locator(".row", { hasText: "All Notes" }).click();
  await card("Gift ideas").click();
  await page.locator(".ed").getByText("Books").click();
  await page.keyboard.press("End");
  await page.keyboard.type(" and a mug");
}

let app = await launch();
try {
  assert.equal(await app.page.locator(".empty").textContent(), "No Notes");
  await shot(app.page, "empty");
  await quit(app);
  check("a fresh install starts empty and closes");

  seed();
  app = await launch("--new-note");
  await app.page.locator(".ed .ln.ph").waitFor();
  await app.page.keyboard.type("Started from the taskbar");
  await app.page.locator(".card", { hasText: "Started from the taskbar" }).waitFor();
  await newNoteTask();
  await quit(app);
  check("New Note starts the app in a new note");

  app = await launch();
  let { page } = app;
  const ed = page.locator(".ed");
  const card = (name) => page.locator(".card", { hasText: name });
  const button = (name) => page.getByRole("button", { name, exact: true });

  await ed.getByText("Weekend trip").waitFor();
  assert.equal(await page.locator(".tbl tr").count(), 3);
  await shot(page, "home");
  check("opens the first note with its table and drawing");
  assert.deepEqual(await page.locator(".newn").evaluate((e) => [getComputedStyle(e).backgroundColor, getComputedStyle(e).color]), ["rgb(102, 160, 200)", "rgb(0, 0, 0)"]);
  assert.equal(await page.locator(".srch").evaluate((e) => getComputedStyle(e).color), "rgb(32, 94, 166)");

  await findInNote(page);

  await page.keyboard.press("Control+n");
  await page.keyboard.type("Half written");
  chooseNewNote();
  await ed.locator(".ln.ph").waitFor();
  await page.keyboard.type("Asked for while open");
  for (const name of ["Half written", "Asked for while open", "Started from the taskbar"]) {
    await card(name).click({ button: "right" });
    await page.getByRole("menuitem", { name: "Delete" }).click();
    await card(name).waitFor({ state: "detached" });
  }
  check("New Note reaches the app that is already open, and what was being typed is saved");

  await page.locator(".ed").getByText("Costs").click();
  await page.keyboard.press("Control+n");
  await page.keyboard.type("Quick");
  await page.keyboard.press("Control+n");
  await page.keyboard.type("Second");
  await card("Quick").waitFor();
  await card("Second").waitFor();
  await card("Quick").click();
  await ed.locator(".ln", { hasText: "Quick" }).waitFor();
  assert.deepEqual(await ed.locator(".ln").allTextContents(), ["Quick"]);
  for (const name of ["Quick", "Second"]) {
    await card(name).click({ button: "right" });
    await page.getByRole("menuitem", { name: "Delete" }).click();
    await card(name).waitFor({ state: "detached" });
  }
  check("two notes typed one right after the other, with no letter lost");

  await page.keyboard.press("Control+n");
  await page.keyboard.type("Shopping");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Rent 1200+350= ");
  await page.keyboard.press("Enter");
  await button("Checklist").click();
  await page.keyboard.type("Milk");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Eggs");
  await card("Shopping").waitFor();
  assert.deepEqual(await ed.locator(".ln").allTextContents(), ["Shopping", "Rent 1200+350=1550", "Milk", "Eggs"]);
  assert.equal(await ed.locator(".ln.ck").count(), 2);
  await ed.locator(".ln.ck").first().click({ position: { x: 8, y: 16 } });
  assert.equal(await ed.locator(".ln.ck.on").count(), 1);
  check("a new note, a sum and a checklist");

  await page.keyboard.press("Control+z");
  assert.equal(await ed.locator(".ln.ck.on").count(), 0);
  await page.keyboard.press("Control+y");
  assert.equal(await ed.locator(".ln.ck.on").count(), 1);
  check("undo and redo");

  await button("Format").click();
  await page.locator(".fp").getByRole("button", { name: "Bold" }).click();
  await page.locator(".fp").getByRole("button", { name: "Orange" }).click();
  assert.equal(await ed.locator("strong .tc3, .tc3 strong").count(), 1);
  await shot(page, "format-panel");
  await page.keyboard.press("Escape");
  check("bold and colored text");

  await button("Table").click();
  await page.keyboard.type("Fruit");
  await page.keyboard.press("Tab");
  await page.keyboard.type("3");
  await page.locator(".ctl").getByRole("button", { name: "Row" }).click();
  await page.keyboard.type("Rice");
  assert.deepEqual(await page.locator(".tbl textarea").evaluateAll((all) => all.map((x) => x.value)), ["Fruit", "3", "Rice", "", "", ""]);
  await shot(page, "table");
  check("a table");

  await page.locator(".rest").click();
  await button("Drawing").click();
  const canvas = page.locator(".drw canvas");
  await canvas.scrollIntoViewIfNeeded();
  const box = await canvas.boundingBox();
  await page.mouse.move(box.x + 60, box.y + 60);
  await page.mouse.down();
  await page.mouse.move(box.x + 200, box.y + 140, { steps: 8 });
  await page.mouse.move(box.x + 330, box.y + 50, { steps: 8 });
  await page.mouse.up();
  await shot(page, "drawing");
  await page.locator(".ctl").getByRole("button", { name: "Done" }).click();
  check("a drawing");

  await button("More").click();
  await page.locator(".cg [data-v='6']").click();
  await page.locator(".eh.tint[data-nc='6']").waitFor();
  await shot(page, "note-menu");
  await page.getByRole("menuitem", { name: "Labels" }).click();
  await page.locator("dialog").getByRole("checkbox", { name: "Ideas" }).click();
  await shot(page, "labels");
  await page.locator("dialog").getByRole("button", { name: "Done" }).click();
  await page.locator(".lch", { hasText: "Ideas" }).waitFor();
  check("a color and a label");

  await page.keyboard.press("Control+Shift+n");
  await page.keyboard.type("Garden");
  await shot(page, "new-folder");
  await page.keyboard.press("Enter");
  await page.locator(".row", { hasText: "Garden" }).waitFor();
  await card("Standup notes").dragTo(page.locator(".row", { hasText: "Garden" }));
  await page.locator(".row", { hasText: "Garden1" }).waitFor();
  await button("New Label").click();
  await page.keyboard.type("ideas");
  assert.match(await page.locator(".err").textContent(), /already a label/);
  await page.keyboard.press("Escape");
  check("a new folder, dragging a note into it, and a label name that is taken");

  await page.keyboard.press("Control+k");
  await shot(page, "search");
  await page.keyboard.type("mango");
  await page.locator(".hit", { hasText: "Mango salad" }).waitFor();
  await shot(page, "search-results");
  await page.keyboard.press("Enter");
  await ed.getByText("Mango salad").waitFor();
  check("search opens a note");

  await card("Gift ideas").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Delete" }).click();
  await card("Gift ideas").waitFor({ state: "detached" });
  await page.locator(".row", { hasText: "Recently Deleted" }).click();
  await card("Gift ideas").click();
  await page.locator(".eh").getByRole("button", { name: "Find in note" }).click();
  await page.keyboard.type("BOOK");
  await page.locator(".fb .fc", { hasText: "1 of 1" }).waitFor();
  await shot(page, "recently-deleted");
  await page.keyboard.press("Escape");
  await page.locator(".eh").getByRole("button", { name: "Restore" }).click();
  await card("Gift ideas").waitFor({ state: "detached" });
  check("deleting and restoring");

  await card("Gift ideas").waitFor({ state: "detached" });
  await page.locator(".row", { hasText: "All Notes" }).click();
  await card("Mango salad").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Lock note" }).click();
  await page.locator(".pin").getByText("Enter a new PIN").waitFor();
  await typePin(page, "2468");
  await page.getByText("Enter it again").waitFor();
  await typePin(page, "1111");
  await page.getByText("didn’t match").waitFor();
  await typePin(page, "2468");
  await page.getByText("Enter it again").waitFor();
  await typePin(page, "2468");
  await page.locator("dialog", { hasText: "Windows Hello isn’t set up" }).waitFor();
  await shot(page, "no-windows-hello");
  await page.locator("dialog").getByRole("button", { name: "Close" }).click();
  await card("Mango salad").waitFor({ state: "detached" });
  await page.locator(".toast", { hasText: "Ctrl+Shift+L" }).waitFor();
  await shot(page, "note-locked");
  assert.equal(await page.locator(".row", { hasText: "Recipes1" }).count(), 1);
  assert.match(storedBody("4"), /^sealed1:/);
  check("locking a note sets up a PIN, hides the note and encrypts it on disk");

  await page.keyboard.press("Control+Shift+L");
  await page.locator(".pin").waitFor();
  await typePin(page, "0000");
  await page.getByText("4 tries left").waitFor();
  await shot(page, "pin-wrong");
  await typePin(page, "2468");
  await card("Mango salad").click();
  await ed.getByText("Green mango").click();
  await page.keyboard.press("End");
  await page.keyboard.type(", chili");
  await shot(page, "locked-notes");
  await page.locator(".row", { hasText: "All Notes" }).click();
  await card("Weekend trip").waitFor();
  assert.equal(await card("Mango salad").count(), 0);
  assert.match(storedBody("4"), /^sealed1:/);
  await assert.rejects(page.evaluate(() => window.__TAURI_INTERNALS__.invoke("locked_notes")), /closed/);
  check("Ctrl+Shift+L opens locked notes with the PIN, edits stay encrypted, and leaving closes them");

  await page.locator(".row", { hasText: "Settings" }).click();
  await page.locator("#dd-theme").click();
  await shot(page, "settings");
  await page.getByRole("menuitemradio", { name: "Dark" }).click();
  await page.locator(".app[data-t=dark]").waitFor();
  await shot(page, "settings-dark");
  await page.locator(".row", { hasText: "All Notes" }).click();
  await card("Weekend trip").click();
  await shot(page, "home-dark");
  await page.keyboard.press("Control+Shift+n");
  await page.keyboard.type("Books");
  await shot(page, "new-folder-dark");
  await page.keyboard.press("Escape");
  await page.locator(".row", { hasText: "Settings" }).click();
  await page.locator("#dd-language").click();
  await page.getByRole("menuitemradio", { name: "မြန်မာ" }).click();
  await page.locator(".app[lang=my]").waitFor();
  await shot(page, "settings-burmese");
  await page.locator("#dd-language").click();
  await page.getByRole("menuitemradio", { name: "English" }).click();
  await page.locator(".row", { hasText: "All Notes" }).click();
  check("theme and language");

  await budget(page);

  await card("Shopping").click();
  await ed.getByText("Eggs").click();
  await page.keyboard.press("End");
  await page.keyboard.type(" x12");
  await quit(app);
  app = await launch();
  page = app.page;
  await page.locator(".app[data-t=dark]").waitFor();
  await page.locator(".card", { hasText: "Shopping" }).click();
  await page.locator(".ed").getByText("Eggs x12").waitFor();
  assert.equal(await page.locator(".drw").count(), 1);
  assert.equal(await page.locator(".tbl textarea").first().inputValue(), "Fruit");
  await page.keyboard.press("Control+Shift+L");
  await page.locator(".pin").waitFor();
  await typePin(page, "2468");
  await page.locator(".card", { hasText: "Mango salad" }).click();
  await page.locator(".ed").getByText("fish sauce, chili").waitFor();
  await page.locator(".row", { hasText: "All Notes" }).click();
  await page.locator(".card", { hasText: "Shopping" }).click();
  await shot(page, "after-restart-dark");
  await signInAndSync(page);
  await quit(app);
  await until("the last change to go up", () => server.note("Gift ideas")?.body.includes("and a mug"));
  check("text typed just before closing is still there after a restart, locked notes open again, and closing sends the last change");
  await restoreElsewhere();
  await takeUpdate();
} catch (e) {
  await app.page.screenshot({ path: join(out, "failed.png") }).catch(() => {});
  console.error("window errors:", app.errors);
  app.app.kill();
  console.error(e);
  process.exit(1);
}
console.log("all passed");
process.exit(0);
