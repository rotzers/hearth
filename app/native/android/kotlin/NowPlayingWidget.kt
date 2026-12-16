package io.github.rotzers.hearth

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.view.KeyEvent
import android.view.View
import android.widget.RemoteViews
import es.antonborri.home_widget.HomeWidgetLaunchIntent
import es.antonborri.home_widget.HomeWidgetProvider

/**
 * Now-playing home-screen widget. State comes from the app (lib/src/widget_publisher.dart);
 * the buttons send ordinary media-button key events to audio_service's receiver, the same path a
 * Bluetooth headset uses, so they work whether or not the Flutter UI is running.
 */
class NowPlayingWidget : HomeWidgetProvider() {
    override fun onUpdate(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetIds: IntArray,
        widgetData: SharedPreferences,
    ) {
        val title = widgetData.getString("title", null).orEmpty()
        val artist = widgetData.getString("artist", null).orEmpty()
        val line = widgetData.getString("line", null).orEmpty()
        val playing = widgetData.getBoolean("playing", false)
        val art = widgetData.getString("art", null)?.let { decodeArt(it) }

        for (id in appWidgetIds) {
            val views = RemoteViews(context.packageName, R.layout.widget_now_playing)
            if (title.isEmpty()) {
                views.setTextViewText(R.id.widget_title, context.getString(R.string.widget_idle))
                views.setViewVisibility(R.id.widget_artist, View.GONE)
            } else {
                views.setTextViewText(R.id.widget_title, title)
                views.setTextViewText(R.id.widget_artist, artist)
                views.setViewVisibility(R.id.widget_artist, if (artist.isEmpty()) View.GONE else View.VISIBLE)
            }
            views.setTextViewText(R.id.widget_line, line)
            views.setViewVisibility(R.id.widget_line, if (line.isEmpty()) View.GONE else View.VISIBLE)

            if (art != null) {
                views.setImageViewBitmap(R.id.widget_art, art)
            } else {
                views.setImageViewResource(R.id.widget_art, R.drawable.widget_art_placeholder)
            }

            views.setImageViewResource(
                R.id.widget_play,
                if (playing) android.R.drawable.ic_media_pause else android.R.drawable.ic_media_play,
            )
            views.setContentDescription(
                R.id.widget_play,
                context.getString(if (playing) R.string.widget_pause else R.string.widget_play),
            )
            views.setOnClickPendingIntent(R.id.widget_play, mediaButton(context, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE))
            views.setOnClickPendingIntent(R.id.widget_next, mediaButton(context, KeyEvent.KEYCODE_MEDIA_NEXT))
            views.setOnClickPendingIntent(R.id.widget_prev, mediaButton(context, KeyEvent.KEYCODE_MEDIA_PREVIOUS))

            val open = HomeWidgetLaunchIntent.getActivity(context, MainActivity::class.java)
            views.setOnClickPendingIntent(R.id.widget_art, open)
            views.setOnClickPendingIntent(R.id.widget_text, open)

            appWidgetManager.updateAppWidget(id, views)
        }
    }

    private fun decodeArt(path: String): Bitmap? = try {
        BitmapFactory.decodeFile(path)
    } catch (_: Throwable) {
        null
    }

    companion object {
        private const val RECEIVER = "com.ryanheise.audioservice.MediaButtonReceiver"

        private fun mediaButton(context: Context, keyCode: Int): PendingIntent {
            val intent = Intent(Intent.ACTION_MEDIA_BUTTON).apply {
                component = ComponentName(context, RECEIVER)
                putExtra(Intent.EXTRA_KEY_EVENT, KeyEvent(KeyEvent.ACTION_DOWN, keyCode))
            }
            // One request code per key, so the three PendingIntents don't replace each other.
            return PendingIntent.getBroadcast(
                context,
                keyCode,
                intent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
        }
    }
}
