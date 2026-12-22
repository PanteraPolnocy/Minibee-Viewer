#!/usr/bin/env node
/**
 * Installs an APK on the Android device adb is connected to (in CI, an
 * emulator), starts it the way a launcher does, and says whether it stays up.
 *
 * A build cannot tell that a library needs a newer Android than minSdk
 * promises: the code compiles, and the app closes the moment it is opened on
 * the older system (0.15.2 did, on Android 7.1). The "Android start check"
 * workflow runs this on an emulator of that age, which no phone here is.
 *
 * The start fails when the device's crash log names the app, when Android
 * reports it as not responding, when its process is gone at the end of the
 * watch, or when none of its screens is the one in front. Staying up is all
 * it proves: whether the page works on that device's WebView is for the
 * screenshot to show, and the result names the WebView it ran on.
 *
 * Usage:
 *   node scripts/android-start-check.mjs <apk> [--watch <seconds>] [--out <folder>]
 */

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const APP_ID = 'com.pantera.minibee_viewer';
const TITLE = 'Android start check';
const USAGE = 'Usage: node scripts/android-start-check.mjs <apk> [--watch <seconds>] [--out <folder>]';
const WATCH_SECONDS = 45;
const POLL_MS = 2_000;
const REPORT_LINES = 60;

// A line of `adb logcat -v threadtime`: date, time, the process that wrote
// it, its thread, the level, the tag, and the message (whatever it holds).
const LOG_LINE = /^\S+\s+\S+\s+(\d+)\s+\d+\s+[A-Z]\s+([^:]*):\s?(.*)$/s;

/** @param {string} line */
function message(line) {
  return LOG_LINE.exec(line)?.[3] ?? line.trim();
}

/**
 * The app's process id in the output of `ps`, or null when it is not running.
 * The name is the last column and the id the second, in Android 7's layout
 * and the later one alike. A process that only starts with the app's name
 * (a service of its own, another build) is not it.
 *
 * @param {unknown} ps
 * @param {string} appId
 * @returns {number | null}
 */
export function pidOf(ps, appId) {
  for (const line of String(ps ?? '').split(/\r?\n/)) {
    const columns = line.trim().split(/\s+/);
    if (columns.length > 2 && columns.at(-1) === appId && /^\d+$/.test(columns[1])) return Number(columns[1]);
  }
  return null;
}

/**
 * The first crash in a device log that names the app, or null when there is
 * none: what caused it, and the lines of the report (everything the same
 * process wrote). Android writes "Process: <app>, PID: n" for an exception
 * nobody caught, and ">>> <app> <<<" for a crash in native code.
 *
 * @param {unknown} log `adb logcat -v threadtime`
 * @param {string} appId
 * @returns {{ cause: string; report: string[] } | null}
 */
export function crashOf(log, appId) {
  const lines = String(log ?? '').split(/\r?\n/);
  const native = `>>> ${appId} <<<`;
  const at = lines.findIndex((l) => l.includes(`Process: ${appId},`) || l.includes(native));
  if (at < 0) return null;
  const writer = LOG_LINE.exec(lines[at])?.[1];
  const report = lines.filter((l, i) => i === at || (writer !== undefined && LOG_LINE.exec(l)?.[1] === writer));
  // An exception stands on the line after the one that names the app. A
  // native report puts the signal a little further down.
  const after = report.slice(report.indexOf(lines[at]) + 1).map(message);
  const cause = lines[at].includes(native) ? after.find((m) => m.startsWith('signal ')) : after[0];
  return { cause: cause ?? message(lines[at]), report };
}

/**
 * What Android wrote when it found the app not responding, or null.
 *
 * @param {unknown} log `adb logcat -v threadtime`
 * @param {string} appId
 * @returns {string | null}
 */
export function notRespondingOf(log, appId) {
  const mark = `ANR in ${appId}`;
  const line = String(log ?? '').split(/\r?\n/).find((l) => l.includes(`${mark} `) || l.trimEnd().endsWith(mark));
  return line === undefined ? null : message(line);
}

/**
 * The screens `dumpsys activity activities` lists as the ones in front, each
 * as "package/class". The label differs a little from one Android to the next
 * (mResumedActivity:, ResumedActivity:, topResumedActivity=); the one that
 * was in front last is not counted.
 *
 * @param {unknown} dump
 * @returns {string[]}
 */
export function resumedActivities(dump) {
  const found = new Set();
  const line = /(?<!Last)ResumedActivity[:=]\s*ActivityRecord\{\S+\s+\S+\s+([^\s}]+)/g;
  for (const match of String(dump ?? '').matchAll(line)) found.add(match[1]);
  return [...found];
}

/**
 * The WebView a process loaded, as "package version", from the line Android
 * writes when one does. Null when it has loaded none.
 *
 * @param {unknown} log `adb logcat -v threadtime`
 * @param {number | null} pid
 * @returns {string | null}
 */
export function webviewOf(log, pid) {
  for (const line of String(log ?? '').split(/\r?\n/)) {
    const [, writer, tag, said] = LOG_LINE.exec(line) ?? [];
    if (Number(writer) !== pid || tag.trim() !== 'WebViewFactory') continue;
    const loaded = /^Loading (\S+) version (\S+)/.exec(said);
    if (loaded) return `${loaded[1]} ${loaded[2]}`;
  }
  return null;
}

/**
 * What went wrong with a start, or null when the app is up. The order names
 * the cause before its symptoms: a crashed app is also gone, and not in front.
 *
 * @param {{ appId: string; crash: { cause: string } | null; notResponding: string | null; pid: number | null; resumed: string[] }} seen
 * @returns {string | null}
 */
export function failureOf({ appId, crash, notResponding, pid, resumed }) {
  if (crash) return `it crashed: ${crash.cause}`;
  if (notResponding) return `Android reports it as not responding: ${notResponding}`;
  if (pid === null) return 'its process is gone';
  if (!resumed.some((activity) => activity.startsWith(`${appId}/`))) {
    return `none of its screens is in front (in front: ${resumed.join(', ') || 'nothing'})`;
  }
  return null;
}

/**
 * Text for the message of a workflow command: what a device wrote must not
 * end the line and start a command of its own.
 *
 * @param {string} text
 */
function oneLine(text) {
  return text.replace(/%/g, '%25').replace(/\r/g, '%0D').replace(/\n/g, '%0A');
}

/** @param {string} text */
function fail(text) {
  console.error(`::error title=${TITLE}::${oneLine(text)}`);
}

/** @param {{ stdout: string; stderr: string }} ran the last thing a command said */
function lastWord(ran) {
  return `${ran.stdout}\n${ran.stderr}`.trim().split(/\r?\n/).at(-1)?.trim() ?? '';
}

/**
 * @typedef {{ status: number; stdout: string; stderr: string }} Ran
 * @typedef {{
 *   adb: (args: string[]) => Ran;
 *   screenshot: () => Buffer | null;
 *   wait: (ms: number) => Promise<unknown>;
 * }} Device
 */

/** @returns {Device} the device adb is connected to */
function connectedDevice() {
  const run = (/** @type {string[]} */ args, /** @type {'utf8' | 'buffer'} */ encoding) => {
    const done = spawnSync('adb', args, { encoding, maxBuffer: 256 * 1024 * 1024 });
    if (done.error) throw new Error(`adb could not be run: ${done.error.message}`);
    return done;
  };
  return {
    adb(args) {
      const done = run(args, 'utf8');
      return { status: done.status ?? 1, stdout: String(done.stdout), stderr: String(done.stderr) };
    },
    screenshot() {
      const done = run(['exec-out', 'screencap', '-p'], 'buffer');
      return done.status === 0 && done.stdout.length > 0 ? /** @type {Buffer} */ (done.stdout) : null;
    },
    wait: (ms) => sleep(ms),
  };
}

/**
 * Every process on the device. Android 7's `ps` lists them all by itself and
 * takes "-A" for a name to look for, so it answers that with the heading
 * alone; a later one lists only its own without it.
 *
 * @param {Device} device
 */
function processes(device) {
  const all = device.adb(['shell', 'ps', '-A']).stdout;
  return /^\S+\s+\d+\s+\d+\s/m.test(all) ? all : device.adb(['shell', 'ps']).stdout;
}

/**
 * @param {string[]} argv
 * @param {Device} [device]
 * @returns {Promise<number>} the exit code
 */
export async function main(argv, device = connectedDevice()) {
  let apk = '';
  let out = '';
  let watch = WATCH_SECONDS;
  const args = argv.slice(2);
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--out') {
      out = args[++i] ?? '';
    } else if (args[i] === '--watch') {
      watch = Number(args[++i]);
    } else if (args[i] === '--help' || args[i] === '-h') {
      console.log(USAGE);
      return 0;
    } else if (!apk) {
      apk = args[i];
    } else {
      console.error(`Unknown argument: ${args[i]}\n${USAGE}`);
      return 2;
    }
  }
  if (!apk || !Number.isFinite(watch) || watch <= 0) {
    console.error(USAGE);
    return 2;
  }

  const shell = (/** @type {string[]} */ ...words) => device.adb(['shell', ...words]).stdout.trim();
  const android = `Android ${shell('getprop', 'ro.build.version.release')} (API ${shell('getprop', 'ro.build.version.sdk')})`;
  console.log(`Device: ${android}`);

  // -g grants the permissions the app would ask for at its first start, so
  // Android's question about them is not the screen found in front.
  const installed = device.adb(['install', '-r', '-g', apk]);
  if (installed.status !== 0 || !/^Success/m.test(installed.stdout)) {
    fail(`${path.basename(apk)} could not be installed on ${android}: ${lastWord(installed)}`);
    return 1;
  }

  device.adb(['logcat', '-c']);
  const started = device.adb(['shell', 'monkey', '-p', APP_ID, '-c', 'android.intent.category.LAUNCHER', '1']);
  if (!started.stdout.includes('Events injected: 1')) {
    fail(`${APP_ID} could not be started on ${android}: ${lastWord(started)}`);
    return 1;
  }
  console.log(`Started ${APP_ID}; watching it for ${watch} s`);

  let crash = null;
  for (let waited = 0; waited < watch * 1000 && !crash; waited += POLL_MS) {
    await device.wait(POLL_MS);
    crash = crashOf(device.adb(['logcat', '-d', '-b', 'crash', '-v', 'threadtime']).stdout, APP_ID);
  }

  const log = device.adb(['logcat', '-d', '-v', 'threadtime']).stdout;
  const pid = pidOf(processes(device), APP_ID);
  const activities = shell('dumpsys', 'activity', 'activities');
  const resumed = resumedActivities(activities);
  if (out) {
    fs.mkdirSync(out, { recursive: true });
    fs.writeFileSync(path.join(out, 'logcat.txt'), log);
    fs.writeFileSync(path.join(out, 'activities.txt'), activities);
    const shot = device.screenshot();
    if (shot) fs.writeFileSync(path.join(out, 'screen.png'), shot);
  }

  const failure = failureOf({ appId: APP_ID, crash, notResponding: notRespondingOf(log, APP_ID), pid, resumed });
  if (failure) {
    // Indented, so that no line a device wrote starts one of the runner's commands.
    for (const line of crash?.report.slice(0, REPORT_LINES) ?? []) console.error(`  ${line}`);
    fail(`${path.basename(apk)} does not start on ${android}: ${failure}`);
    return 1;
  }
  const up = `${path.basename(apk)} starts on ${android}: still running after ${watch} s (process ${pid}), `
    + `in front: ${resumed.join(', ')}, WebView: ${webviewOf(log, pid) ?? 'none loaded'}`;
  console.log(`::notice title=${TITLE}::${oneLine(up)}`);
  return 0;
}

const invokedDirectly = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (invokedDirectly) {
  try {
    process.exitCode = await main(process.argv);
  } catch (error) {
    fail(error instanceof Error ? error.message : String(error));
    process.exitCode = 2;
  }
}
