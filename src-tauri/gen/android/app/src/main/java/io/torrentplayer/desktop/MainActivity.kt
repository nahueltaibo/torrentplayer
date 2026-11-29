package io.torrentplayer.desktop

import android.content.pm.ActivityInfo
import android.graphics.Color
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.View
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat

class MainActivity : TauriActivity() {
  // Back steps through the UI's own history (see App.svelte). When there is none left the app
  // goes to the background instead of finishing: finishing stops playback, and the engine's
  // shutdown then aborts the process.
  override val handleBackNavigation: Boolean = false

  private val main = Handler(Looper.getMainLooper())
  private var webView: WebView? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    // Dark bars with light icons, to match the app; the content is padded clear of them.
    enableEdgeToEdge(
      statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
      navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
    )
    super.onCreate(savedInstanceState)
    window.decorView.setBackgroundColor(Color.rgb(0x0b, 0x0b, 0x0f))
    val content = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
      WindowInsetsCompat.CONSUMED
    }
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        val view = webView
        if (view == null) {
          moveTaskToBack(true)
          return
        }
        view.evaluateJavascript("window.__torrentPlayerBack?.() === true") { handled ->
          if (handled != "true") {
            moveTaskToBack(true)
          }
        }
      }
    })
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    this.webView = webView
    // Only the app's bundled page loads in this webview (see the CSP in tauri.conf.json).
    webView.addJavascriptInterface(MediaBridge(), "TorrentPlayerAndroid")
    PlaybackService.commandSink = { command, arg ->
      main.post {
        webView.evaluateJavascript("window.__torrentPlayerMedia?.('$command', $arg)", null)
      }
    }
  }

  override fun onDestroy() {
    PlaybackService.commandSink = null
    super.onDestroy()
  }

  /** Receives playback state from ui/src/lib/nativeMedia.ts. */
  private inner class MediaBridge {
    @JavascriptInterface
    fun update(stateJson: String) {
      main.post { PlaybackService.report(this@MainActivity, stateJson) }
    }

    @JavascriptInterface
    fun setFullscreen(on: Boolean, landscape: Boolean) {
      main.post {
        val bars = WindowCompat.getInsetsController(window, window.decorView)
        if (on) {
          bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
          bars.hide(WindowInsetsCompat.Type.systemBars())
        } else {
          bars.show(WindowInsetsCompat.Type.systemBars())
        }
        requestedOrientation = if (landscape) {
          ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        } else {
          ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
      }
    }
  }
}
