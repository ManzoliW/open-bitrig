package dev.rig.hellorig

import android.app.Activity
import android.os.Bundle
import android.widget.*

class MainActivity : Activity() {
    private val title by lazy<TextView> { TextView(this).apply { text = "Hello, rig!"; textSize = 34f } }
    private val subtitle by lazy { TextView(this).apply { text = "Built anywhere, driven from anywhere." } }
    private val button by lazy { Button(this) }
    private var taps = 0

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        say("HelloRig started")

        button.text = "Tapped $taps times"
        button.setOnClickListener {
            taps += 1
            button.text = "Tapped $taps times"
            say("tapped $taps times")
        }

        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = android.view.Gravity.CENTER
            setPadding(48, 48, 48, 48)
            addView(title)
            addView(subtitle)
            addView(button)
        })
    }

    /** To logcat under the tag HelloRig, and to stdout (logcat tag System.out). */
    private fun say(message: String) {
        android.util.Log.i("HelloRig", message)
        println(message)
    }
}
