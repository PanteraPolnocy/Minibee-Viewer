package com.pantera.minibee_viewer

import android.app.UiModeManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.Bundle
import android.system.Os
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.InputMethodManager
import android.webkit.JavascriptInterface
import android.webkit.WebSettings
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.lang.ref.WeakReference
import kotlin.system.exitProcess
import org.json.JSONObject

class MainActivity : TauriActivity() {
  // The window insets as a CSS-variable assignment, kept so a late-loading
  // page can still receive them (see the retries in onWebViewCreate).
  private var safeAreaJs: String = ""
  private var webViewRef: WebView? = null
  // Default-network tracking (see watchNetwork): the network last reported,
  // and whether it went away without a successor yet. Both are only touched
  // from the callback's own thread; the callback handle is for onDestroy.
  @Volatile private var lastNetwork: Network? = null
  private var sawLoss = false
  private var networkCallback: ConnectivityManager.NetworkCallback? = null
  // Whether this device is a television (see isTelevision); asked once.
  private val television: Boolean by lazy { isTelevision(this) }

  companion object {
    // The live activity, reachable from ConnectionService so notification
    // buttons can call into the page. Weak: the service must never keep a
    // finished activity alive.
    @Volatile private var current: WeakReference<MainActivity>? = null

    fun runJs(code: String) {
      val activity = current?.get() ?: return
      activity.runOnUiThread {
        try {
          activity.webViewRef?.evaluateJavascript(code, null)
        } catch (_: Exception) {
        }
      }
    }

    // A television - Fire TV, Android TV - is driven by a remote: no touch,
    // no pointer, a five-way pad. The page asks (MinibeeAndroid.isTelevision)
    // and turns its pad navigation on; the activity forwards the remote's
    // other keys (dispatchKeyEvent) and Back ends in a logout question
    // instead of a quiet move to the background. Any one of the three signs
    // is enough: the system's UI mode, the leanback feature, or Amazon's own
    // Fire TV feature.
    fun isTelevision(context: Context): Boolean {
      return try {
        val ui = context.getSystemService(Context.UI_MODE_SERVICE) as? UiModeManager
        val pm = context.packageManager
        ui?.currentModeType == Configuration.UI_MODE_TYPE_TELEVISION ||
          pm.hasSystemFeature(PackageManager.FEATURE_LEANBACK) ||
          pm.hasSystemFeature("amazon.hardware.fire_tv")
      } catch (_: Exception) {
        false
      }
    }

    // Close the viewer for good: finish() takes the keep-alive service down
    // with the activity (see onDestroy). The page calls this once it has
    // logged out (MinibeeAndroid.exitApp).
    fun finishCurrent() {
      val activity = current?.get() ?: return
      activity.runOnUiThread {
        try {
          activity.finish()
        } catch (_: Exception) {
        }
      }
    }
  }

  // A remote's keys that a WebView does not reliably hand to the page: Menu
  // (the page opens the context menu of whatever has the focus, the remote's
  // stand-in for a long-press) and the media row (play/pause for the parcel's
  // music, rewind and fast-forward for the tab before and after). Only on a
  // television - a phone's keys are left alone - and only on release, so a
  // held key is one press. The five-way pad itself reaches the page as
  // ordinary arrow and Enter keys, with one exception: over a text field the
  // WebView keeps the centre key to itself (see selectReleased). While the
  // on-screen keyboard is up the keys go to it, not here.
  override fun dispatchKeyEvent(event: KeyEvent): Boolean {
    if (television) {
      val key = when (event.keyCode) {
        KeyEvent.KEYCODE_MENU -> "menu"
        KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
        KeyEvent.KEYCODE_MEDIA_PLAY,
        KeyEvent.KEYCODE_MEDIA_PAUSE -> "playpause"
        KeyEvent.KEYCODE_MEDIA_REWIND,
        KeyEvent.KEYCODE_MEDIA_PREVIOUS -> "previous"
        KeyEvent.KEYCODE_MEDIA_FAST_FORWARD,
        KeyEvent.KEYCODE_MEDIA_NEXT -> "next"
        else -> null
      }
      if (key != null) {
        if (event.action == KeyEvent.ACTION_UP) {
          runJs("window.BeeRemoteNav && BeeRemoteNav.remoteKey('$key');")
        }
        return true
      }
      if (event.keyCode == KeyEvent.KEYCODE_DPAD_CENTER &&
        event.action == KeyEvent.ACTION_UP && !event.isCanceled
      ) {
        val handled = super.dispatchKeyEvent(event)
        selectReleased()
        return handled
      }
    }
    return super.dispatchKeyEvent(event)
  }

  // The pad's centre key over a text field is the WebView's own: it raises
  // the on-screen keyboard when the key is let go and tells the page nothing
  // of the press. So the page is told here, once the WebView has had the
  // release, and answers whether a text field it holds has just asked for
  // its keyboard - which is then asked for from this side as well, for a
  // WebView that left it down. Anywhere else the page answers nothing and
  // the press is what it always was.
  private fun selectReleased() {
    val webView = webViewRef ?: return
    try {
      webView.evaluateJavascript(
        "(window.BeeRemoteNav && BeeRemoteNav.selectReleased && BeeRemoteNav.selectReleased()) || ''"
      ) { result ->
        if (result?.trim()?.trim('"') == "keyboard") showKeyboard(webView)
      }
    } catch (_: Exception) {
    }
  }

  private fun showKeyboard(webView: WebView) {
    try {
      val input = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
      input?.showSoftInput(webView, 0)
    } catch (_: Exception) {
    }
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    // Recents, or a message alert left in the shade, brings this activity
    // back after the process died, skipping the launcher - and the pass flag
    // died with the process. A copy no store installed has nobody to ask and
    // opens as it always did. A store copy starts over at the gate (see
    // restartAtTheGate).
    if (!AgeGateActivity.passedThisProcess) {
      if (AgeGateActivity.asksAStore(this)) restartAtTheGate()
      AgeGateActivity.passedThisProcess = true
    }
    exportDataDir()
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    current = WeakReference(this)
    requestNotificationPermission()
    startKeepAlive()
    installBackHandler()
    watchNetwork()
  }

  // The gate, in a process of its own: the gate is put on top of a cleared
  // task and this process ends at once, before the viewer is started in it
  // (super.onCreate has not run), so Android starts a new one for the gate.
  // Starting the viewer here and finishing this activity for the gate would
  // not do: the viewer ends the whole process when the activity it opened in
  // is destroyed, and that would take the gate - or the viewer opened after
  // it - down too.
  private fun restartAtTheGate(): Nothing {
    try {
      startActivity(
        Intent(this, AgeGateActivity::class.java)
          .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
      )
    } catch (_: Exception) {
      // Nothing to start over in: the process still ends, and the icon
      // starts at the gate.
    }
    android.os.Process.killProcess(android.os.Process.myPid())
    exitProcess(0)
  }

  // The Rust core derives the login device id (hwid.rs) without an AppHandle,
  // so it cannot ask Tauri for the app data directory; hand it the same path
  // Tauri's PathPlugin resolves (Context.dataDir) through the process
  // environment, before super.onCreate loads the native library. hwid.rs can
  // rebuild the path from /proc on its own, so a failure here is not fatal.
  private fun exportDataDir() {
    try {
      Os.setenv("MINIBEE_DATA_DIR", dataDir.absolutePath, true)
    } catch (_: Exception) {
    }
  }

  // Back: Tauri's activity leaves it to the default, which finishes the
  // activity on the first press while the Rust session (and the keep-alive
  // service) live on, orphaned. Ask the page first - it closes whatever is
  // open (a dialog, an IM thread, an editor) and otherwise says whether a
  // session is live. Live: the task moves to the background like any
  // messenger, the foreground service keeps the connection. Not live, or no
  // usable answer: finish, which takes the service down (see onDestroy).
  private fun installBackHandler() {
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        val webView = webViewRef
        if (webView == null) {
          finish()
          return
        }
        try {
          webView.evaluateJavascript(
            "(window.MinibeeAndroidBack && window.MinibeeAndroidBack()) || 'default'"
          ) { result -> onBackVerdict(result) }
        } catch (_: Exception) {
          finish()
        }
      }
    })
  }

  private fun onBackVerdict(result: String?) {
    // evaluateJavascript hands back a JSON value, so a string arrives quoted;
    // anything else (null, an error) falls through to the default.
    when (result?.trim()?.trim('"')) {
      "handled" -> {}
      "background" -> moveTaskToBack(true)
      else -> finish()
    }
  }

  // The keep-alive service (and its permanent notification) runs for the whole
  // life of the viewer, not just while backgrounded. Starting it only from
  // onPause raced the onResume stopService: the service could be stopped before
  // it ever promoted itself, and the system killed the app with
  // ForegroundServiceDidNotStartInTimeException. Starting from the foreground
  // is always permitted, and there is no stop to race against anymore.
  private fun startKeepAlive() {
    try {
      ContextCompat.startForegroundService(this, Intent(this, ConnectionService::class.java))
    } catch (_: Exception) {
      // Some OEMs restrict this; the app then just behaves as a plain app.
    }
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    webViewRef = webView
    // Lets the page feed the keep-alive notification (unread IMs, music and
    // voice state). Only the bundled app ever loads in this WebView, and the
    // interface accepts nothing but display state, so the exposure is minimal.
    webView.addJavascriptInterface(NotificationBridge(applicationContext), "MinibeeAndroid")
    // Parcel music streams are nearly always plain http:// Shoutcast/Icecast,
    // while the app itself is served over https - mixed content to Android.
    //
    // COMPATIBILITY_MODE is not enough: current WebView auto-upgrades mixed
    // audio to https and blocks it when the stream host has no TLS, which is
    // the norm for Shoutcast. ALWAYS_ALLOW is what actually lets it play. The
    // exposure stays small because the page itself is bundled - the audio
    // element is the only remote subresource the UI ever loads.
    webView.settings.mixedContentMode = WebSettings.MIXED_CONTENT_ALWAYS_ALLOW

    // Edge-to-edge puts the page under the status and gesture bars, and
    // Android's WebView never fills CSS env(safe-area-inset-*). Hand the real
    // window insets to the page's --safe-* variables so the top bar clears
    // the clock and the bottom nav clears the gesture strip.
    //
    // Edge-to-edge also means nothing makes the window smaller for the
    // on-screen keyboard any more: left alone, the keyboard lies over the
    // bottom of the page, the field being typed into included. So the page
    // is lifted by the keyboard's height (see liftAboveKeyboard), and what
    // the keyboard covers - the bar at the bottom is under it - no longer
    // counts towards the bottom clearance.
    ViewCompat.setOnApplyWindowInsetsListener(webView) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      val keyboard = keyboardHeight(insets)
      liftAboveKeyboard(view, keyboard)
      val bottom = (bars.bottom - keyboard).coerceAtLeast(0)
      val d = resources.displayMetrics.density
      safeAreaJs = "var s=document.documentElement.style;" +
        "s.setProperty('--safe-top','${bars.top / d}px');" +
        "s.setProperty('--safe-bottom','${bottom / d}px');" +
        "s.setProperty('--safe-left','${bars.left / d}px');" +
        "s.setProperty('--safe-right','${bars.right / d}px');"
      applySafeArea(webView)
      insets
    }
    // The first insets can land before the page exists; a few retries around
    // startup make sure the loaded document gets them too.
    for (delay in longArrayOf(500, 1500, 4000)) {
      webView.postDelayed({ applySafeArea(webView) }, delay)
    }
  }

  // How much of the bottom of the window the on-screen keyboard covers, in
  // pixels: 0 while it is down, and for one that floats over the page or is
  // plugged in.
  private fun keyboardHeight(insets: WindowInsetsCompat): Int {
    if (!insets.isVisible(WindowInsetsCompat.Type.ime())) return 0
    return insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
  }

  // The page is the whole content of the window. Padding the frame it sits
  // in by the keyboard's height makes the WebView that much shorter, and the
  // page lays itself out in what is left - the way it does in any smaller
  // window - with the WebView scrolling the field being typed into back into
  // view.
  private fun liftAboveKeyboard(webView: View, keyboard: Int) {
    val frame = webView.parent as? View ?: return
    if (frame.paddingBottom == keyboard) return
    frame.setPadding(frame.paddingLeft, frame.paddingTop, frame.paddingRight, keyboard)
  }

  private fun applySafeArea(webView: WebView) {
    if (safeAreaJs.isNotEmpty()) {
      try {
        webView.evaluateJavascript(safeAreaJs, null)
      } catch (_: Exception) {
      }
    }
  }

  // The sim circuit is UDP over whatever network the phone had at login; a
  // switch (wifi <-> LTE, a VPN coming up) strands it silently, and the core
  // would only notice through its 100 s watchdog. Track the default network
  // and tell the page, which forwards to the core (sl_network_changed) so the
  // circuit is probed right away. Needs ACCESS_NETWORK_STATE (manifest). The
  // callbacks arrive on a connectivity thread; runJs hops to the UI thread.
  private fun watchNetwork() {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) return
    try {
      val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
      val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
          // The first callback right after registering only describes the
          // network already in use; from then on a different Network (or one
          // arriving after a loss) is a real change.
          val previous = lastNetwork
          val changed = sawLoss || (previous != null && previous != network)
          sawLoss = false
          lastNetwork = network
          if (changed) runJs("window.BeeAndroidBridge && BeeAndroidBridge.networkChanged();")
        }

        override fun onLost(network: Network) {
          if (network == lastNetwork) {
            lastNetwork = null
            sawLoss = true
          }
        }
      }
      cm.registerDefaultNetworkCallback(callback)
      networkCallback = callback
    } catch (_: Exception) {
      // Missing permission, too many callbacks, an OEM quirk: the core's
      // watchdog still catches a dead circuit, only later.
    }
  }

  private fun unwatchNetwork() {
    val callback = networkCallback ?: return
    networkCallback = null
    try {
      val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
      cm.unregisterNetworkCallback(callback)
    } catch (_: Exception) {
    }
  }

  override fun onStart() {
    super.onStart()
    ConnectionService.activityVisible = true
    // Whatever the message notification was alerting about is on screen now.
    ConnectionService.clearImAlert(this)
  }

  override fun onStop() {
    super.onStop()
    ConnectionService.activityVisible = false
  }

  override fun onPause() {
    super.onPause()
    // Leaving the foreground is still inside the grace window where starting a
    // foreground service is allowed; re-assert in case it died while we were up.
    startKeepAlive()
  }

  override fun onResume() {
    super.onResume()
    // Also revives the service after a system kill (memory pressure, a
    // battery restriction): a fresh start while visible is always allowed.
    startKeepAlive()
  }

  override fun onDestroy() {
    if (current?.get() === this) current = null
    webViewRef = null
    unwatchNetwork()
    // Closed for real (finish), not a system-initiated teardown: take the
    // keep-alive and its notification down with the viewer. ConnectionService's
    // onTaskRemoved covers the swipe-away-from-recents path.
    if (isFinishing) {
      try {
        stopService(Intent(this, ConnectionService::class.java))
      } catch (_: Exception) {
      }
    }
    super.onDestroy()
  }

  // The page's side of the notification: android-bridge.ts pushes a small JSON
  // state blob here whenever music, voice or unread IMs change. Runs on a
  // WebView worker thread - only writes plain fields and re-posts. The two
  // other hooks are for a television: what kind of device this is, and
  // closing the app once the page has logged out.
  private class NotificationBridge(private val context: Context) {
    @JavascriptInterface
    fun isTelevision(): Boolean = MainActivity.isTelevision(context)

    @JavascriptInterface
    fun exitApp() {
      MainActivity.finishCurrent()
    }

    @JavascriptInterface
    fun updateState(json: String) {
      try {
        val state = JSONObject(json)
        ConnectionService.musicAvailable = state.optBoolean("musicAvailable")
        ConnectionService.musicPlaying = state.optBoolean("musicPlaying")
        ConnectionService.voiceConnected = state.optBoolean("voiceConnected")
        ConnectionService.voiceMuted = state.optBoolean("voiceMuted", true)
        ConnectionService.unreadIms = state.optInt("unreadIms").coerceIn(0, 9999)
        ConnectionService.lastMessage = state.optString("lastMessage").take(200)
        ConnectionService.imAlerts = state.optInt("imAlerts").coerceIn(0, 1_000_000)
        ConnectionService.imAlertText = state.optString("imAlertText").take(200)
      } catch (_: Exception) {
        return
      }
      ConnectionService.refresh(context)
    }
  }

  private fun requestNotificationPermission() {
    // The foreground service needs a visible notification; Android 13+ gates it
    // behind a runtime grant. If denied, the service still runs (notification is
    // just suppressed), so this is best-effort.
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
      val granted = ContextCompat.checkSelfPermission(
        this, android.Manifest.permission.POST_NOTIFICATIONS
      ) == PackageManager.PERMISSION_GRANTED
      if (!granted) {
        ActivityCompat.requestPermissions(
          this, arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 1
        )
      }
    }
  }
}
