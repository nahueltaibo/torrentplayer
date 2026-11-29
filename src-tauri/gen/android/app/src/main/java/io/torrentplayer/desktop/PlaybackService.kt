package io.torrentplayer.desktop

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import org.json.JSONObject

/**
 * Keeps playback alive in the background. The webview's media element does the playing; this
 * service holds the foreground notification, a MediaSession for the lock screen, notification
 * and headset buttons, and a Wi-Fi lock so the swarm keeps streaming with the screen off.
 */
class PlaybackService : Service() {
  companion object {
    private const val CHANNEL_ID = "playback"
    private const val NOTIFICATION_ID = 1
    private const val EXTRA_STATE = "state"
    private const val ACTION_COMMAND = "io.torrentplayer.desktop.COMMAND"
    private const val EXTRA_COMMAND = "command"
    // Between two queue items the player reports "stopped" and then "playing" again; waiting
    // keeps the service in the foreground, which Android would not let it re-enter from the
    // background.
    private const val STOP_DELAY_MS = 15_000L

    @Volatile private var instance: PlaybackService? = null

    /** Delivers notification and lock-screen commands to the webview (set by MainActivity). */
    @Volatile var commandSink: ((String, Long) -> Unit)? = null

    /** Called on the main thread with the state JSON the UI reported. */
    fun report(context: Context, stateJson: String) {
      val running = instance
      if (running != null) {
        running.update(stateJson)
      } else if (JSONObject(stateJson).optString("state") == "playing") {
        // Playback just started, so the app is in the foreground and may start the service.
        val intent = Intent(context, PlaybackService::class.java).putExtra(EXTRA_STATE, stateJson)
        context.startForegroundService(intent)
      }
    }
  }

  private val handler = Handler(Looper.getMainLooper())
  private val stopLater = Runnable {
    stopForeground(STOP_FOREGROUND_REMOVE)
    stopSelf()
  }
  private lateinit var session: MediaSession
  private lateinit var wifiLock: WifiManager.WifiLock
  private var inForeground = false

  override fun onCreate() {
    super.onCreate()
    instance = this
    val manager = getSystemService(NotificationManager::class.java)
    manager.createNotificationChannel(
      NotificationChannel(CHANNEL_ID, "Playback", NotificationManager.IMPORTANCE_LOW)
    )
    session = MediaSession(this, "TorrentPlayer").apply {
      setCallback(object : MediaSession.Callback() {
        override fun onPlay() = send("play")
        override fun onPause() = send("pause")
        override fun onStop() = send("pause")
        override fun onSkipToNext() = send("next")
        override fun onSkipToPrevious() = send("previous")
        override fun onSeekTo(pos: Long) = send("seekTo", pos)
      })
      setSessionActivity(openAppIntent())
      isActive = true
    }
    // LOW_LATENCY, the replacement, only holds while the app is in the foreground.
    @Suppress("DEPRECATION")
    val mode = WifiManager.WIFI_MODE_FULL_HIGH_PERF
    wifiLock = getSystemService(WifiManager::class.java).createWifiLock(mode, "TorrentPlayer:stream")
    wifiLock.setReferenceCounted(false)
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    intent?.getStringExtra(EXTRA_STATE)?.let { update(it) }
    if (intent?.action == ACTION_COMMAND) {
      intent.getStringExtra(EXTRA_COMMAND)?.let { send(it) }
    }
    // A service started for a state must enter the foreground even if that state was odd.
    if (!inForeground) {
      enterForeground(buildNotification("TorrentPlayer", null, false, false))
    }
    return START_NOT_STICKY
  }

  private fun send(command: String, arg: Long = 0) {
    commandSink?.invoke(command, arg)
  }

  fun update(stateJson: String) {
    val json = JSONObject(stateJson)
    val state = json.optString("state")
    val title = json.optString("title", "TorrentPlayer")
    val subtitle = if (json.isNull("subtitle")) null else json.optString("subtitle")
    val hasNext = json.optBoolean("hasNext")
    val position = json.optLong("positionMs")
    val duration = json.optLong("durationMs", -1)
    val rate = json.optDouble("rate", 1.0).toFloat()
    val playing = state == "playing"

    session.setMetadata(
      MediaMetadata.Builder()
        .putString(MediaMetadata.METADATA_KEY_TITLE, title)
        .putString(MediaMetadata.METADATA_KEY_ARTIST, subtitle)
        .putLong(MediaMetadata.METADATA_KEY_DURATION, duration)
        .build()
    )
    var actions = PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or
      PlaybackState.ACTION_PLAY_PAUSE or PlaybackState.ACTION_SEEK_TO or
      PlaybackState.ACTION_SKIP_TO_PREVIOUS or PlaybackState.ACTION_STOP
    if (hasNext) {
      actions = actions or PlaybackState.ACTION_SKIP_TO_NEXT
    }
    val sessionState = when (state) {
      "playing" -> PlaybackState.STATE_PLAYING
      "paused" -> PlaybackState.STATE_PAUSED
      else -> PlaybackState.STATE_STOPPED
    }
    session.setPlaybackState(
      PlaybackState.Builder()
        .setActions(actions)
        .setState(sessionState, position, if (playing) rate else 0f)
        .build()
    )

    val notification = buildNotification(title, subtitle, playing, hasNext)
    handler.removeCallbacks(stopLater)
    when (state) {
      "playing" -> {
        enterForeground(notification)
        wifiLock.acquire()
      }
      "paused" -> {
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, notification)
        wifiLock.release()
      }
      else -> {
        wifiLock.release()
        handler.postDelayed(stopLater, STOP_DELAY_MS)
      }
    }
  }

  private fun enterForeground(notification: Notification) {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
    } else {
      startForeground(NOTIFICATION_ID, notification)
    }
    inForeground = true
  }

  private fun buildNotification(
    title: String,
    subtitle: String?,
    playing: Boolean,
    hasNext: Boolean,
  ): Notification {
    val actions = mutableListOf(
      action(android.R.drawable.ic_media_previous, "Previous", "previous"),
      if (playing) action(android.R.drawable.ic_media_pause, "Pause", "pause")
      else action(android.R.drawable.ic_media_play, "Play", "play"),
    )
    if (hasNext) {
      actions.add(action(android.R.drawable.ic_media_next, "Next", "next"))
    }
    val compact = if (hasNext) intArrayOf(0, 1, 2) else intArrayOf(0, 1)
    return Notification.Builder(this, CHANNEL_ID)
      .setSmallIcon(android.R.drawable.ic_media_play)
      .setContentTitle(title)
      .setContentText(subtitle)
      .setContentIntent(openAppIntent())
      .setOngoing(playing)
      .setVisibility(Notification.VISIBILITY_PUBLIC)
      .setActions(*actions.toTypedArray())
      .setStyle(
        Notification.MediaStyle()
          .setMediaSession(session.sessionToken)
          .setShowActionsInCompactView(*compact)
      )
      .build()
  }

  private fun action(icon: Int, label: String, command: String): Notification.Action {
    val intent = Intent(this, PlaybackService::class.java)
      .setAction(ACTION_COMMAND)
      .putExtra(EXTRA_COMMAND, command)
    val pending = PendingIntent.getService(
      this, command.hashCode(), intent,
      PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )
    return Notification.Action.Builder(Icon.createWithResource(this, icon), label, pending).build()
  }

  private fun openAppIntent(): PendingIntent = PendingIntent.getActivity(
    this, 0,
    Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
    PendingIntent.FLAG_IMMUTABLE,
  )

  override fun onTaskRemoved(rootIntent: Intent?) {
    // The user swiped the app away: the webview, and with it playback, is gone.
    stopForeground(STOP_FOREGROUND_REMOVE)
    stopSelf()
  }

  override fun onDestroy() {
    handler.removeCallbacks(stopLater)
    wifiLock.release()
    session.release()
    instance = null
    super.onDestroy()
  }

  override fun onBind(intent: Intent?): IBinder? = null
}
