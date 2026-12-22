// Tests for scripts/android-start-check.mjs, which the "Android start check"
// workflow runs against an emulator: it installs an APK, starts it, and fails
// when the app does not stay up. The device's answers below are what the
// emulators gave (shortened): Android 7.1's, where the check matters most, and
// Android 14's, which words most of them differently.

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
const HOME = 'com.google.android.apps.nexuslauncher/.NexusLauncherActivity';

const PS_ANDROID_7 = `USER     PID   PPID  VSIZE  RSS     WCHAN    PC         NAME
root      1     0     16056  1532  SyS_epoll_ 0000000000 S /init
system    1593  1298  1737192 139344 SyS_epoll_ 0000000000 S system_server
u0_a84    3702  1298  1100000 40000 SyS_epoll_ 0000000000 S ${APP}:voice
u0_a84    3679  1298  1291380 101536 SyS_epoll_ 0000000000 S ${APP}
`;
const PS_ANDROID_7_WITHOUT_IT = PS_ANDROID_7.split('\n').filter((l) => !l.includes(APP)).join('\n');
// What Android 7 answers to `ps -A`: it looks for a process named "-A".
const PS_HEADING_ONLY = 'USER     PID   PPID  VSIZE  RSS     WCHAN    PC         NAME\n';
const PS_ANDROID_14 = `USER           PID  PPID     VSZ    RSS WCHAN            ADDR S NAME
root             1     0 10902536   5204 0                   0 S init
u0_a192       3391   357 15364996 181204 0                   0 S ${APP}
u0_a193       3460   357 15000000 100000 0                   0 S ${APP}.debug
`;

// 0.15.2 on Android 7.1, after an unrelated crash of another app's.
const CRASH_JAVA = `--------- beginning of crash
12-22 06:59:31.100  1811  1811 E AndroidRuntime: FATAL EXCEPTION: main
12-22 06:59:31.100  1811  1811 E AndroidRuntime: Process: com.example.other, PID: 1811
12-22 06:59:31.100  1811  1811 E AndroidRuntime: java.lang.IllegalStateException: not ours
12-22 06:59:33.621  3806  3806 E AndroidRuntime: FATAL EXCEPTION: main
12-22 06:59:33.621  3806  3806 E AndroidRuntime: Process: ${APP}, PID: 3806
12-22 06:59:33.621  3806  3806 E AndroidRuntime: java.lang.NoClassDefFoundError: Failed resolution of: Ljava/lang/BootstrapMethodError;
12-22 06:59:33.621  3806  3806 E AndroidRuntime: \tat app.tauri.plugin.PluginManager.<clinit>(r8-map-id-e80a0a0ae3c8:22)
12-22 06:59:33.621  3806  3806 E AndroidRuntime: \tat ${APP}.TauriActivity.onCreate(r8-map-id-e80a0a0ae3c8:4)
12-22 06:59:33.621  3806  3806 E AndroidRuntime: Caused by: java.lang.ClassNotFoundException: Didn't find class "java.lang.BootstrapMethodError" on path: DexPathList[[zip file "/data/app/${APP}-1/base.apk"]]
`;
// A crash in native code, as Android 14 reports one.
const CRASH_NATIVE = `--------- beginning of crash
12-22 06:59:44.412  3391  3420 F libc    : Fatal signal 6 (SIGABRT), code -1 (SI_QUEUE) in tid 3420 (tokio-runtime-w), pid 3391 (minibee_viewer)
12-22 06:59:44.530  3601  3601 F DEBUG   : *** *** *** *** *** *** *** *** *** *** *** *** *** *** *** ***
12-22 06:59:44.530  3601  3601 F DEBUG   : pid: 3391, tid: 3420, name: tokio-runtime-w  >>> ${APP} <<<
12-22 06:59:44.530  3601  3601 F DEBUG   : uid: 10192
12-22 06:59:44.530  3601  3601 F DEBUG   : signal 6 (SIGABRT), code -1 (SI_QUEUE), fault addr --------
12-22 06:59:44.530  3601  3601 F DEBUG   : backtrace:
`;

// A start that stays up: the app loads its WebView and its screen is drawn.
const LOG_ANDROID_7 = `--------- beginning of system
12-22 06:59:29.381  1593  3483 I ActivityManager: Start proc 3679:${APP}/u0a84 for activity ${APP}/.AgeGateActivity
--------- beginning of main
12-22 06:59:29.650  3702  3702 I WebViewFactory: Loading com.example.other version 1.0 (code 1)
12-22 06:59:29.707  3679  3679 I WebViewFactory: Loading com.android.chrome version 69.0.3497.100 (code 349710067)
12-22 06:59:29.758  3679  3679 I cr_LibraryLoader: Expected native library version number "69.0.3497.100", actual native library version number "69.0.3497.100"
12-22 06:59:30.304  1593  1652 I ActivityManager: Displayed ${APP}/.MainActivity: +678ms (total +933ms)
`;
const LOG_ANDROID_14 = `--------- beginning of main
12-22 06:59:42.243  3391  3391 I WebViewFactory: Loading com.google.android.webview version 113.0.5672.136 (code 567263637)
--------- beginning of system
12-22 06:59:43.742   521   541 I ActivityTaskManager: Displayed ${APP}/.MainActivity for user 0: +3s711ms
`;
const NOT_RESPONDING = `12-22 07:00:10.001  1593  1614 E ActivityManager: ANR in ${APP} (${APP}/.MainActivity)\n`;

const ACTIVITIES_ANDROID_7 = `ACTIVITY MANAGER ACTIVITIES (dumpsys activity activities)
Display #0 (activities from top to bottom):
  Stack #1:
      * Hist #0: ActivityRecord{cde2c90 u0 ${APP}/.MainActivity t6}
    mResumedActivity: ActivityRecord{cde2c90 u0 ${APP}/.MainActivity t6}
    mLastPausedActivity: ActivityRecord{c3d15fe u0 ${APP}/.AgeGateActivity t6 f}
  Stack #0:
      * Hist #0: ActivityRecord{315fc77 u0 ${HOME} t5}
    mLastPausedActivity: ActivityRecord{315fc77 u0 ${HOME} t5}
  mFocusedActivity: ActivityRecord{cde2c90 u0 ${APP}/.MainActivity t6}
`;
const ACTIVITIES_ANDROID_14 = `ACTIVITY MANAGER ACTIVITIES (dumpsys activity activities)
Display #0 (activities from top to bottom):
  * Task{8cba60e #8 type=standard A=10192:${APP} U=0 visible=true visibleRequested=true mode=fullscreen translucent=false sz=1}
    mLastPausedActivity: ActivityRecord{a5d0409 u0 ${APP}/.AgeGateActivity t-1 f}}
    topResumedActivity=ActivityRecord{c1c28e9 u0 ${APP}/.MainActivity t8}
    * Hist  #0: ActivityRecord{c1c28e9 u0 ${APP}/.MainActivity t8}
  ResumedActivity: ActivityRecord{c1c28e9 u0 ${APP}/.MainActivity t8}
  mFocusedApp=ActivityRecord{c1c28e9 u0 ${APP}/.MainActivity t8}
`;
// After 0.15.2 closed: its two screens are still listed, the home screen is in front.
const ACTIVITIES_AFTER_THE_CRASH = `ACTIVITY MANAGER ACTIVITIES (dumpsys activity activities)
Display #0 (activities from top to bottom):
  Stack #0:
      * Hist #0: ActivityRecord{8d7e9bb u0 ${HOME} t5}
    mResumedActivity: ActivityRecord{8d7e9bb u0 ${HOME} t5}
    mLastPausedActivity: ActivityRecord{8d7e9bb u0 ${HOME} t5}
  Stack #1:
      * Hist #1: ActivityRecord{7c047fd u0 ${APP}/.MainActivity t6 f}
      * Hist #0: ActivityRecord{6b0e18a u0 ${APP}/.AgeGateActivity t6 f}
    mLastPausedActivity: ActivityRecord{7c047fd u0 ${APP}/.MainActivity t6 f}
  mFocusedActivity: ActivityRecord{8d7e9bb u0 ${HOME} t5}
`;

// A device that answers adb the way a start that stays up on Android 7.1
// does; a test replaces the answers it is about. An answer may be a function,
// for one that changes while the app is watched, and adb being asked anything
// that is not listed fails the test.
function device(answers = {}) {
  const said = {
    'shell getprop ro.build.version.release': '7.1.1\n',
    'shell getprop ro.build.version.sdk': '25\n',
    'install -r -g builds/app.apk': 'Performing Streamed Install\nSuccess\n',
    'logcat -c': '',
    [`shell monkey -p ${APP} -c android.intent.category.LAUNCHER 1`]: 'Events injected: 1\n',
    'logcat -d -b crash -v threadtime': '',
    'logcat -d -v threadtime': LOG_ANDROID_7,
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

const ANDROID_14 = {
  'shell getprop ro.build.version.release': '14\n',
  'shell getprop ro.build.version.sdk': '34\n',
  'logcat -d -v threadtime': LOG_ANDROID_14,
  'shell ps -A': PS_ANDROID_14,
  'shell ps': PS_HEADING_ONLY,
  'shell dumpsys activity activities': ACTIVITIES_ANDROID_14,
};

// Runs the check against a device: its exit code, and the lines it printed.
async function check(t, dev, ...args) {
  const lines = [];
  t.mock.method(console, 'log', (line) => lines.push(...String(line).split('\n')));
  t.mock.method(console, 'error', (line) => lines.push(...String(line).split('\n')));
  const code = await main(['node', 'android-start-check.mjs', ...args], dev);
  return { code, lines };
}

test('finds the app among the processes, in the old layout and the later one', () => {
  assert.equal(pidOf(PS_ANDROID_7, APP), 3679);
  assert.equal(pidOf(PS_ANDROID_14, APP), 3391);
});

test('an app that is not running has no process, whatever else carries its name', () => {
  assert.equal(pidOf(PS_ANDROID_7_WITHOUT_IT, APP), null);
  assert.equal(pidOf(PS_HEADING_ONLY, APP), null);
  assert.equal(pidOf(`u0_a193 3460 357 15000000 100000 0 0 S ${APP}.debug\n`, APP), null);
  assert.equal(pidOf(`u0_a84 3702 1298 1100000 40000 SyS_epoll_ 0000000000 S ${APP}:voice\n`, APP), null);
  assert.equal(pidOf(`u0_a85 3711 1298 1100000 40000 SyS_epoll_ 0000000000 S org.example.${APP}\n`, APP), null);
  assert.equal(pidOf('', APP), null);
  assert.equal(pidOf(undefined, APP), null);
});

test('reads the cause of an uncaught exception, and only that crash', () => {
  const crash = crashOf(CRASH_JAVA, APP);
  assert.equal(crash.cause, 'java.lang.NoClassDefFoundError: Failed resolution of: Ljava/lang/BootstrapMethodError;');
  assert.equal(crash.report.length, 6);
  assert.match(crash.report[0], /3806 E AndroidRuntime: FATAL EXCEPTION: main$/);
  assert.match(crash.report[5], /Caused by: java\.lang\.ClassNotFoundException/);
  assert.ok(crash.report.every((line) => !line.includes('not ours')));
});

test('reads the signal of a crash in native code from the report that names the app', () => {
  const crash = crashOf(CRASH_NATIVE, APP);
  assert.equal(crash.cause, 'signal 6 (SIGABRT), code -1 (SI_QUEUE), fault addr --------');
  // The report is the crash reporter's; the line the dying process wrote itself is not part of it.
  assert.equal(crash.report.length, 5);
  assert.ok(crash.report.every((line) => line.includes(' 3601 ')));
});

test('a crash log that names other apps only is no crash of this one', () => {
  assert.equal(crashOf(CRASH_JAVA.replaceAll(APP, 'com.example.third'), APP), null);
  assert.equal(crashOf(CRASH_JAVA.replaceAll(`${APP},`, `${APP}.debug,`), APP), null);
  assert.equal(crashOf('--------- beginning of crash\n', APP), null);
  assert.equal(crashOf('', APP), null);
  assert.equal(crashOf(undefined, APP), null);
});

test('a line that names the app in another layout is still a crash, with that line for a cause', () => {
  const crash = crashOf(`E/AndroidRuntime( 3806): Process: ${APP}, PID: 3806\n`, APP);
  assert.deepEqual(crash, {
    cause: `E/AndroidRuntime( 3806): Process: ${APP}, PID: 3806`,
    report: [`E/AndroidRuntime( 3806): Process: ${APP}, PID: 3806`],
  });
});

test('reads what Android wrote when the app stopped responding', () => {
  assert.equal(notRespondingOf(LOG_ANDROID_7 + NOT_RESPONDING, APP), `ANR in ${APP} (${APP}/.MainActivity)`);
  assert.equal(notRespondingOf(`12-22 07:00:10.001  1593  1614 E ActivityManager: ANR in ${APP}\n`, APP), `ANR in ${APP}`);
  assert.equal(notRespondingOf(LOG_ANDROID_7, APP), null);
  assert.equal(notRespondingOf(NOT_RESPONDING.replaceAll(APP, `${APP}.debug`), APP), null);
  assert.equal(notRespondingOf(undefined, APP), null);
});

test('lists the screens in front, however that Android labels them', () => {
  assert.deepEqual(resumedActivities(ACTIVITIES_ANDROID_7), [`${APP}/.MainActivity`]);
  assert.deepEqual(resumedActivities(ACTIVITIES_ANDROID_14), [`${APP}/.MainActivity`]);
  assert.deepEqual(resumedActivities(ACTIVITIES_AFTER_THE_CRASH), [HOME]);
  assert.deepEqual(resumedActivities(`  topResumedActivity=ActivityRecord{c1c28e9 u0 ${APP}/.MainActivity t8}\n`), [`${APP}/.MainActivity`]);
  assert.deepEqual(resumedActivities(undefined), []);
});

test('a screen that is no longer in front is not listed', () => {
  assert.deepEqual(resumedActivities('    mResumedActivity: null\n'), []);
  assert.deepEqual(resumedActivities(`  mLastResumedActivity=ActivityRecord{c1c28e9 u0 ${APP}/.MainActivity t8}\n`), []);
  assert.deepEqual(resumedActivities(`    mLastPausedActivity: ActivityRecord{7c047fd u0 ${APP}/.MainActivity t6 f}\n`), []);
});

test('reads the WebView the app loaded, not another process\'s', () => {
  assert.equal(webviewOf(LOG_ANDROID_7, 3679), 'com.android.chrome 69.0.3497.100');
  assert.equal(webviewOf(LOG_ANDROID_14, 3391), 'com.google.android.webview 113.0.5672.136');
  assert.equal(webviewOf(LOG_ANDROID_7, 3702), 'com.example.other 1.0');
  assert.equal(webviewOf(LOG_ANDROID_7, 1593), null);
  assert.equal(webviewOf(LOG_ANDROID_7, null), null);
  assert.equal(webviewOf(undefined, 3679), null);
  // Only the line that says so counts, whoever else mentions a version.
  assert.equal(webviewOf('12-22 06:59:29.758  3679  3679 I cr_LibraryLoader: Loading x version 1\n', 3679), null);
});

test('a start is judged by its cause first, then by what the cause left behind', () => {
  const up = { appId: APP, crash: null, notResponding: null, pid: 3679, resumed: [`${APP}/.MainActivity`] };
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
    failureOf({ ...up, resumed: [HOME, `${APP}.debug/.MainActivity`] }),
    `none of its screens is in front (in front: ${HOME}, ${APP}.debug/.MainActivity)`,
  );
});

test('a start that stays up passes, and the result names the device and the WebView', async (t) => {
  const dev = device();
  const { code, lines } = await check(t, dev, 'builds/app.apk', '--watch', '6');
  assert.equal(code, 0);
  assert.equal(lines[0], 'Device: Android 7.1.1 (API 25)');
  assert.equal(
    lines.at(-1),
    '::notice title=Android start check::app.apk starts on Android 7.1.1 (API 25): '
      + `still running after 6 s (process 3679), in front: ${APP}/.MainActivity, WebView: com.android.chrome 69.0.3497.100`,
  );
  // Watched for all the time asked for, the crash log read every two seconds.
  assert.deepEqual(dev.waits, [2000, 2000, 2000]);
  assert.equal(dev.asked.filter((a) => a === 'logcat -d -b crash -v threadtime').length, 3);
  // Installed with its permissions granted, and the log cleared, before the start.
  const order = ['install -r -g builds/app.apk', 'logcat -c', `shell monkey -p ${APP} -c android.intent.category.LAUNCHER 1`];
  assert.deepEqual(dev.asked.filter((a) => order.includes(a)), order);
});

test('an app that is up without a WebView passes, and the result says it loaded none', async (t) => {
  const log = LOG_ANDROID_7.split('\n').filter((l) => !l.includes(' 3679 ')).join('\n');
  const { code, lines } = await check(t, device({ 'logcat -d -v threadtime': log }), 'builds/app.apk', '--watch', '2');
  assert.equal(code, 0);
  assert.match(lines.at(-1), /, WebView: none loaded$/);
});

test('the processes are listed the way that Android lists all of them', async (t) => {
  // Android 7 answers "ps -A" with the heading alone, so plain "ps" is asked too.
  const old = device();
  assert.equal((await check(t, old, 'builds/app.apk', '--watch', '2')).code, 0);
  assert.ok(old.asked.includes('shell ps'));

  // A later one lists them all for "ps -A", and only its own without it.
  const later = device(ANDROID_14);
  const { code, lines } = await check(t, later, 'builds/app.apk', '--watch', '2');
  assert.equal(code, 0);
  assert.equal(
    lines.at(-1),
    '::notice title=Android start check::app.apk starts on Android 14 (API 34): '
      + `still running after 2 s (process 3391), in front: ${APP}/.MainActivity, WebView: com.google.android.webview 113.0.5672.136`,
  );
  assert.ok(!later.asked.includes('shell ps'));
});

test('a crash ends the watch at once and fails with its cause below its report', async (t) => {
  let reads = 0;
  const dev = device({
    'logcat -d -b crash -v threadtime': () => (++reads < 2 ? '' : CRASH_JAVA),
    'shell ps': PS_ANDROID_7_WITHOUT_IT,
    'shell dumpsys activity activities': ACTIVITIES_AFTER_THE_CRASH,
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
  assert.equal(report.length, 6);
  assert.ok(report.every((l) => l.startsWith('  12-22 ')), 'no line of the device starts a line of the output');
  assert.ok(lines.every((l) => !l.includes('not ours')));
});

test('an app that is gone, in the background or not responding fails without a crash', async (t) => {
  const gone = await check(t, device({ 'shell ps': PS_ANDROID_7_WITHOUT_IT }), 'builds/app.apk', '--watch', '2');
  assert.equal(gone.code, 1);
  assert.match(gone.lines.at(-1), /^::error title=Android start check::app\.apk does not start on .*: its process is gone$/);

  const behind = await check(t, device({ 'shell dumpsys activity activities': ACTIVITIES_AFTER_THE_CRASH }), 'builds/app.apk', '--watch', '2');
  assert.equal(behind.code, 1);
  assert.ok(behind.lines.at(-1).endsWith(`: none of its screens is in front (in front: ${HOME})`));

  const stuck = await check(t, device({ 'logcat -d -v threadtime': LOG_ANDROID_7 + NOT_RESPONDING }), 'builds/app.apk', '--watch', '2');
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
  assert.equal(fs.readFileSync(path.join(out, 'logcat.txt'), 'utf8'), LOG_ANDROID_7);
  assert.equal(fs.readFileSync(path.join(out, 'activities.txt'), 'utf8'), ACTIVITIES_ANDROID_7.trim());
  assert.equal(fs.readFileSync(path.join(out, 'screen.png'), 'utf8'), 'a picture');

  // A device that gives no picture still leaves the rest.
  const blind = { ...device(), screenshot: () => null };
  const second = path.join(folder, 'blind');
  assert.equal((await check(t, blind, 'builds/app.apk', '--watch', '2', '--out', second)).code, 0);
  assert.deepEqual(fs.readdirSync(second).sort(), ['activities.txt', 'logcat.txt']);

  // They are kept for a start that failed too: that is when they are read.
  const third = path.join(folder, 'failed');
  const failed = device({ 'logcat -d -b crash -v threadtime': CRASH_JAVA });
  assert.equal((await check(t, failed, 'builds/app.apk', '--out', third)).code, 1);
  assert.deepEqual(fs.readdirSync(third).sort(), ['activities.txt', 'logcat.txt', 'screen.png']);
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
