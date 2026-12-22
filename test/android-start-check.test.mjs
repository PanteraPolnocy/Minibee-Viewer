// Tests for scripts/android-start-check.mjs, which the "Android start check"
// workflow runs against an emulator: it installs an APK, starts it, and fails
// when the app does not stay up. The device's answers below are in the layouts
// adb gives them in, Android 7's (where the check matters most) and a later one's.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';

import {
  crashOf,
  failureOf,
  main,
  notRespondingOf,
  pidOf,
  resumedActivities,
  webviewOf,
} from '../scripts/android-start-check.mjs';

const APP = 'com.pantera.minibee_viewer';

const PS_ANDROID_7 = `USER     PID   PPID  VSIZE  RSS     WCHAN    PC         NAME
root      1     0     16056  1532  SyS_epoll_ 0000000000 S /init
system    1503  1220  1737192 139344 SyS_epoll_ 0000000000 S system_server
u0_a34    2990  1220  1100000 40000 SyS_epoll_ 0000000000 S ${APP}:voice
u0_a34    2861  1220  1291380 101536 SyS_epoll_ 0000000000 S ${APP}
`;
const PS_ANDROID_7_WITHOUT_IT = PS_ANDROID_7.split('\n').filter((l) => !l.includes(APP)).join('\n');
// What Android 7 answers to `ps -A`: it looks for a process named "-A".
const PS_HEADING_ONLY = 'USER     PID   PPID  VSIZE  RSS     WCHAN    PC         NAME\n';
const PS_LATER = `USER           PID  PPID     VSZ    RSS WCHAN            ADDR S NAME
root             1     0 10902536   5204 0                   0 S init
u0_a190       6021   357 15364996 181204 0                   0 S ${APP}
u0_a191       6090   357 15000000 100000 0                   0 S ${APP}.debug
`;

// The crash 0.15.2 closed with on Android 7.1, after an unrelated one of
// another app's.
const CRASH_JAVA = `--------- beginning of crash
12-22 08:10:01.100  1811  1811 E AndroidRuntime: FATAL EXCEPTION: main
12-22 08:10:01.100  1811  1811 E AndroidRuntime: Process: com.example.other, PID: 1811
12-22 08:10:01.100  1811  1811 E AndroidRuntime: java.lang.IllegalStateException: not ours
12-22 08:10:05.711  2861  2861 E AndroidRuntime: FATAL EXCEPTION: main
12-22 08:10:05.711  2861  2861 E AndroidRuntime: Process: ${APP}, PID: 2861
12-22 08:10:05.711  2861  2861 E AndroidRuntime: java.lang.NoClassDefFoundError: Failed resolution of: Ljava/lang/BootstrapMethodError;
12-22 08:10:05.711  2861  2861 E AndroidRuntime: \tat ${APP}.MainActivity.onCreate(MainActivity.kt:170)
12-22 08:10:05.711  2861  2861 E AndroidRuntime: Caused by: java.lang.ClassNotFoundException: Didn't find class "java.lang.BootstrapMethodError"
`;
const CRASH_NATIVE = `--------- beginning of crash
12-22 08:12:00.412  6021  6044 F libc    : Fatal signal 6 (SIGABRT), code -1 (SI_QUEUE) in tid 6044 (tokio-runtime-w), pid 6021 (minibee_viewer)
12-22 08:12:00.530  6101  6101 F DEBUG   : *** *** *** *** *** *** *** *** *** *** *** *** *** *** *** ***
12-22 08:12:00.530  6101  6101 F DEBUG   : pid: 6021, tid: 6044, name: tokio-runtime-w  >>> ${APP} <<<
12-22 08:12:00.530  6101  6101 F DEBUG   : uid: 10190
12-22 08:12:00.530  6101  6101 F DEBUG   : signal 6 (SIGABRT), code -1 (SI_QUEUE), fault addr --------
12-22 08:12:00.530  6101  6101 F DEBUG   : backtrace:
`;
const QUIET_LOG = `--------- beginning of main
12-22 08:10:05.100  2861  2861 I MinibeeViewer: started
--------- beginning of system
12-22 08:10:05.400  1503  1520 I ActivityManager: Displayed ${APP}/.MainActivity: +412ms
`;
const NOT_RESPONDING = `12-22 08:13:10.001  1503  1520 E ActivityManager: ANR in ${APP} (${APP}/.MainActivity)\n`;

const ACTIVITIES_ANDROID_7 = `ACTIVITY MANAGER ACTIVITIES (dumpsys activity activities)
Display #0 (activities from top to bottom):
  Stack #1:
    Task id #6
      * Hist #0: ActivityRecord{1c1d1cb u0 ${APP}/.MainActivity t6}
    mResumedActivity: ActivityRecord{1c1d1cb u0 ${APP}/.MainActivity t6}
    mLastPausedActivity: ActivityRecord{9be21f0 u0 ${APP}/.AgeGateActivity t6}
  Stack #0:
    mResumedActivity: null
  mFocusedActivity: ActivityRecord{1c1d1cb u0 ${APP}/.MainActivity t6}
`;
const ACTIVITIES_LATER = `ACTIVITY MANAGER ACTIVITIES (dumpsys activity activities)
Display #0 (activities from top to bottom):
  * Task{4be0a1 #12 type=standard A=10190:${APP}}
    mLastPausedActivity: ActivityRecord{77aa01 u0 ${APP}/.AgeGateActivity t12}
  ResumedActivity: ActivityRecord{c9a2d1 u0 ${APP}/.MainActivity t12}
  topResumedActivity=ActivityRecord{c9a2d1 u0 ${APP}/.MainActivity t12}
  mLastResumedActivity=ActivityRecord{5d01e7 u0 com.android.launcher3/.Launcher t5}
`;
const ACTIVITIES_HOME = `Display #0 (activities from top to bottom):
  Stack #0:
    mResumedActivity: ActivityRecord{5d01e7 u0 com.android.launcher3/.Launcher t5}
`;

const WEBVIEW = `Current WebView Update Service state
  Fallback logic enabled: true
  Current WebView package (name, version): (com.google.android.webview, 55.0.2883.91)
  Minimum WebView version code: 288300000
`;

// A device that answers adb the way a start that stays up on Android 7.1
// does; a test replaces the answers it is about. An answer may be a function,
// for one that changes while the app is watched, and adb being asked anything
// that is not listed fails the test.
function device(answers = {}) {
  const said = {
    'shell getprop ro.build.version.release': '7.1.1\n',
    'shell getprop ro.build.version.sdk': '25\n',
    'shell dumpsys webviewupdate': WEBVIEW,
    'install -r -g builds/app.apk': 'Performing Streamed Install\nSuccess\n',
    'logcat -c': '',
    [`shell monkey -p ${APP} -c android.intent.category.LAUNCHER 1`]: 'Events injected: 1\n',
    'logcat -d -b crash -v threadtime': '',
    'logcat -d -v threadtime': QUIET_LOG,
    'shell ps -A': PS_HEADING_ONLY,
    'shell ps': PS_ANDROID_7,
    'shell dumpsys activity activities': ACTIVITIES_ANDROID_7,
    ...answers,
  };
  const asked = [];
  const waits = [];
  return {
    asked,
    waits,
    adb(args) {
      const key = args.join(' ');
      asked.push(key);
      assert.ok(key in said, `adb was asked something the check should not need: ${key}`);
      const answer = typeof said[key] === 'function' ? said[key]() : said[key];
      return typeof answer === 'string' ? { status: 0, stdout: answer, stderr: '' } : answer;
    },
    screenshot: () => Buffer.from('a picture'),
    wait(ms) {
      waits.push(ms);
      return Promise.resolve();
    },
  };
}

// Runs the check against a device: its exit code, and the lines it printed.
async function check(t, dev, ...args) {
  const lines = [];
  t.mock.method(console, 'log', (line) => lines.push(...String(line).split('\n')));
  t.mock.method(console, 'error', (line) => lines.push(...String(line).split('\n')));
  const code = await main(['node', 'android-start-check.mjs', ...args], dev);
  return { code, lines };
}

test('finds the app among the processes, in the old layout and the later one', () => {
  assert.equal(pidOf(PS_ANDROID_7, APP), 2861);
  assert.equal(pidOf(PS_LATER, APP), 6021);
});

test('an app that is not running has no process, whatever else carries its name', () => {
  assert.equal(pidOf(PS_ANDROID_7_WITHOUT_IT, APP), null);
  assert.equal(pidOf(PS_HEADING_ONLY, APP), null);
  assert.equal(pidOf(`u0_a191 6090 357 15000000 100000 0 0 S ${APP}.debug\n`, APP), null);
  assert.equal(pidOf(`u0_a34 2990 1220 1100000 40000 SyS_epoll_ 0000000000 S ${APP}:voice\n`, APP), null);
  assert.equal(pidOf(`u0_a35 3011 1220 1100000 40000 SyS_epoll_ 0000000000 S org.example.${APP}\n`, APP), null);
  assert.equal(pidOf('', APP), null);
  assert.equal(pidOf(undefined, APP), null);
});

test('reads the cause of an uncaught exception, and only that crash', () => {
  const crash = crashOf(CRASH_JAVA, APP);
  assert.equal(crash.cause, 'java.lang.NoClassDefFoundError: Failed resolution of: Ljava/lang/BootstrapMethodError;');
  assert.equal(crash.report.length, 5);
  assert.match(crash.report[0], /2861 E AndroidRuntime: FATAL EXCEPTION: main$/);
  assert.match(crash.report[4], /Caused by: java\.lang\.ClassNotFoundException/);
  assert.ok(crash.report.every((line) => !line.includes('not ours')));
});

test('reads the signal of a crash in native code from the report that names the app', () => {
  const crash = crashOf(CRASH_NATIVE, APP);
  assert.equal(crash.cause, 'signal 6 (SIGABRT), code -1 (SI_QUEUE), fault addr --------');
  // The report is the crash reporter's; the line the dying process wrote itself is not part of it.
  assert.equal(crash.report.length, 5);
  assert.ok(crash.report.every((line) => line.includes(' 6101 ')));
});

test('a crash log that names other apps only is no crash of this one', () => {
  assert.equal(crashOf(CRASH_JAVA.replaceAll(APP, 'com.example.third'), APP), null);
  assert.equal(crashOf(CRASH_JAVA.replaceAll(`${APP},`, `${APP}.debug,`), APP), null);
  assert.equal(crashOf('--------- beginning of crash\n', APP), null);
  assert.equal(crashOf('', APP), null);
  assert.equal(crashOf(undefined, APP), null);
});

test('a line that names the app in another layout is still a crash, with that line for a cause', () => {
  const crash = crashOf(`E/AndroidRuntime( 2861): Process: ${APP}, PID: 2861\n`, APP);
  assert.deepEqual(crash, {
    cause: `E/AndroidRuntime( 2861): Process: ${APP}, PID: 2861`,
    report: [`E/AndroidRuntime( 2861): Process: ${APP}, PID: 2861`],
  });
});

test('reads what Android wrote when the app stopped responding', () => {
  assert.equal(notRespondingOf(QUIET_LOG + NOT_RESPONDING, APP), `ANR in ${APP} (${APP}/.MainActivity)`);
  assert.equal(notRespondingOf(`12-22 08:13:10.001  1503  1520 E ActivityManager: ANR in ${APP}\n`, APP), `ANR in ${APP}`);
  assert.equal(notRespondingOf(QUIET_LOG, APP), null);
  assert.equal(notRespondingOf(NOT_RESPONDING.replaceAll(APP, `${APP}.debug`), APP), null);
  assert.equal(notRespondingOf(undefined, APP), null);
});

test('lists the screens in front, however that Android labels them', () => {
  assert.deepEqual(resumedActivities(ACTIVITIES_ANDROID_7), [`${APP}/.MainActivity`]);
  assert.deepEqual(resumedActivities(ACTIVITIES_LATER), [`${APP}/.MainActivity`]);
  assert.deepEqual(resumedActivities(ACTIVITIES_HOME), ['com.android.launcher3/.Launcher']);
  assert.deepEqual(resumedActivities(`  topResumedActivity=ActivityRecord{c9a2d1 u0 ${APP}/.MainActivity t12}\n`), [`${APP}/.MainActivity`]);
  assert.deepEqual(resumedActivities('  mResumedActivity: null\n'), []);
  assert.deepEqual(resumedActivities(undefined), []);
});

test('reads the WebView a device gives its apps', () => {
  assert.equal(webviewOf(WEBVIEW), 'com.google.android.webview 55.0.2883.91');
  assert.equal(webviewOf('Current WebView Update Service state\n'), null);
  assert.equal(webviewOf(undefined), null);
});

test('a start is judged by its cause first, then by what the cause left behind', () => {
  const up = { appId: APP, crash: null, notResponding: null, pid: 2861, resumed: [`${APP}/.MainActivity`] };
  assert.equal(failureOf(up), null);
  assert.equal(failureOf({ ...up, resumed: [`${APP}/.AgeGateActivity`] }), null);

  const crash = { cause: 'java.lang.Error: no' };
  assert.equal(failureOf({ ...up, crash, notResponding: 'ANR in it', pid: null, resumed: [] }), 'it crashed: java.lang.Error: no');
  assert.equal(
    failureOf({ ...up, notResponding: 'ANR in it', pid: null, resumed: [] }),
    'Android reports it as not responding: ANR in it',
  );
  assert.equal(failureOf({ ...up, pid: null, resumed: [] }), 'its process is gone');
  assert.equal(failureOf({ ...up, resumed: [] }), 'none of its screens is in front (in front: nothing)');
  assert.equal(
    failureOf({ ...up, resumed: ['com.android.launcher3/.Launcher', `${APP}.debug/.MainActivity`] }),
    `none of its screens is in front (in front: com.android.launcher3/.Launcher, ${APP}.debug/.MainActivity)`,
  );
});

test('a start that stays up passes, and the result names the device', async (t) => {
  const dev = device();
  const { code, lines } = await check(t, dev, 'builds/app.apk', '--watch', '6');
  assert.equal(code, 0);
  assert.equal(lines[0], 'Device: Android 7.1.1 (API 25), WebView com.google.android.webview 55.0.2883.91');
  assert.equal(
    lines.at(-1),
    '::notice title=Android start check::app.apk starts on Android 7.1.1 (API 25): '
      + `still running after 6 s (process 2861), in front: ${APP}/.MainActivity`,
  );
  // Watched for all the time asked for, the crash log read every two seconds.
  assert.deepEqual(dev.waits, [2000, 2000, 2000]);
  assert.equal(dev.asked.filter((a) => a === 'logcat -d -b crash -v threadtime').length, 3);
  // Installed with its permissions granted, and the log cleared, before the start.
  const order = ['install -r -g builds/app.apk', 'logcat -c', `shell monkey -p ${APP} -c android.intent.category.LAUNCHER 1`];
  assert.deepEqual(dev.asked.filter((a) => order.includes(a)), order);
});

test('the processes are listed the way that Android lists all of them', async (t) => {
  // Android 7 answers "ps -A" with the heading alone, so plain "ps" is asked too.
  const old = device();
  assert.equal((await check(t, old, 'builds/app.apk', '--watch', '2')).code, 0);
  assert.ok(old.asked.includes('shell ps'));

  // A later one lists them all for "ps -A", and only its own without it.
  const later = device({ 'shell ps -A': PS_LATER, 'shell ps': PS_HEADING_ONLY, 'shell dumpsys activity activities': ACTIVITIES_LATER });
  const { code, lines } = await check(t, later, 'builds/app.apk', '--watch', '2');
  assert.equal(code, 0);
  assert.match(lines.at(-1), /\(process 6021\)/);
  assert.ok(!later.asked.includes('shell ps'));
});

test('a crash ends the watch at once and fails with its cause above its report', async (t) => {
  let reads = 0;
  const dev = device({
    'logcat -d -b crash -v threadtime': () => (++reads < 2 ? '' : CRASH_JAVA),
    'shell ps': PS_ANDROID_7_WITHOUT_IT,
    'shell dumpsys activity activities': ACTIVITIES_HOME,
  });
  const { code, lines } = await check(t, dev, 'builds/app.apk');
  assert.equal(code, 1);
  assert.deepEqual(dev.waits, [2000, 2000]);
  assert.equal(
    lines.at(-1),
    '::error title=Android start check::app.apk does not start on Android 7.1.1 (API 25): '
      + 'it crashed: java.lang.NoClassDefFoundError: Failed resolution of: Ljava/lang/BootstrapMethodError;',
  );
  const report = lines.slice(lines.findIndex((l) => l.includes('FATAL EXCEPTION')), -1);
  assert.equal(report.length, 5);
  assert.ok(report.every((l) => l.startsWith('  12-22 ')), 'no line of the device starts a line of the output');
  assert.ok(lines.every((l) => !l.includes('not ours')));
});

test('an app that is gone, in the background or not responding fails without a crash', async (t) => {
  const gone = await check(t, device({ 'shell ps': PS_ANDROID_7_WITHOUT_IT }), 'builds/app.apk', '--watch', '2');
  assert.equal(gone.code, 1);
  assert.match(gone.lines.at(-1), /^::error title=Android start check::app\.apk does not start on .*: its process is gone$/);

  const behind = await check(t, device({ 'shell dumpsys activity activities': ACTIVITIES_HOME }), 'builds/app.apk', '--watch', '2');
  assert.equal(behind.code, 1);
  assert.match(behind.lines.at(-1), /: none of its screens is in front \(in front: com\.android\.launcher3\/\.Launcher\)$/);

  const stuck = await check(t, device({ 'logcat -d -v threadtime': QUIET_LOG + NOT_RESPONDING }), 'builds/app.apk', '--watch', '2');
  assert.equal(stuck.code, 1);
  assert.match(stuck.lines.at(-1), /: Android reports it as not responding: ANR in com\.pantera\.minibee_viewer \(/);
});

test('an APK the device refuses, or one with nothing to start, is reported and not watched', async (t) => {
  const refused = device({
    'install -r -g builds/app.apk': {
      status: 1,
      stdout: 'Performing Streamed Install\n',
      stderr: 'adb: failed to install builds/app.apk: Failure [INSTALL_FAILED_NO_MATCHING_ABIS]\n',
    },
  });
  const first = await check(t, refused, 'builds/app.apk');
  assert.equal(first.code, 1);
  assert.equal(
    first.lines.at(-1),
    '::error title=Android start check::app.apk could not be installed on Android 7.1.1 (API 25): '
      + 'adb: failed to install builds/app.apk: Failure [INSTALL_FAILED_NO_MATCHING_ABIS]',
  );
  assert.ok(refused.asked.every((a) => !a.includes('monkey')));
  assert.deepEqual(refused.waits, []);

  // An old adb reports a failed install with exit code 0.
  const quietly = device({ 'install -r -g builds/app.apk': 'Failure [INSTALL_FAILED_OLDER_SDK]\n' });
  assert.equal((await check(t, quietly, 'builds/app.apk')).code, 1);
  assert.ok(quietly.asked.every((a) => !a.includes('monkey')));

  const nothing = device({
    [`shell monkey -p ${APP} -c android.intent.category.LAUNCHER 1`]: '** No activities found to run, monkey aborted.\n',
  });
  const second = await check(t, nothing, 'builds/app.apk');
  assert.equal(second.code, 1);
  assert.match(second.lines.at(-1), /could not be started on Android 7\.1\.1 \(API 25\): \*\* No activities found to run, monkey aborted\.$/);
  assert.deepEqual(nothing.waits, []);
});

test('what a device wrote cannot end the line of the result', async (t) => {
  const odd = CRASH_JAVA.replace('Failed resolution of: Ljava/lang/BootstrapMethodError;', '100% wrong\rsecond');
  const { lines } = await check(t, device({ 'logcat -d -b crash -v threadtime': odd }), 'builds/app.apk');
  assert.match(lines.at(-1), /: it crashed: java\.lang\.NoClassDefFoundError: 100%25 wrong%0Dsecond$/);
});

test('the device log, the screens and a screenshot are kept when a folder is given', async (t) => {
  const folder = fs.mkdtempSync(path.join(os.tmpdir(), 'start-check-'));
  t.after(() => fs.rmSync(folder, { recursive: true, force: true }));
  const out = path.join(folder, 'kept');
  assert.equal((await check(t, device(), 'builds/app.apk', '--watch', '2', '--out', out)).code, 0);
  assert.deepEqual(fs.readdirSync(out).sort(), ['activities.txt', 'logcat.txt', 'screen.png']);
  assert.equal(fs.readFileSync(path.join(out, 'logcat.txt'), 'utf8'), QUIET_LOG);
  assert.equal(fs.readFileSync(path.join(out, 'activities.txt'), 'utf8'), ACTIVITIES_ANDROID_7.trim());
  assert.equal(fs.readFileSync(path.join(out, 'screen.png'), 'utf8'), 'a picture');

  // A device that gives no picture still leaves the rest.
  const blind = { ...device(), screenshot: () => null };
  const second = path.join(folder, 'blind');
  assert.equal((await check(t, blind, 'builds/app.apk', '--watch', '2', '--out', second)).code, 0);
  assert.deepEqual(fs.readdirSync(second).sort(), ['activities.txt', 'logcat.txt']);
});

test('a call that makes no sense asks the device nothing', async (t) => {
  for (const args of [[], ['--watch', '5'], ['a.apk', 'b.apk'], ['a.apk', '--watch', 'long'], ['a.apk', '--watch', '0'], ['a.apk', '--watch']]) {
    const dev = device();
    const { code, lines } = await check(t, dev, ...args);
    assert.equal(code, 2, `arguments: ${args.join(' ')}`);
    assert.match(lines.at(-1), /^Usage: node scripts\/android-start-check\.mjs <apk>/);
    assert.deepEqual(dev.asked, []);
  }
  const help = await check(t, device(), '--help');
  assert.equal(help.code, 0);
  assert.match(help.lines[0], /^Usage: /);
});
