package app.moloshare

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.widget.Toast

class RemoteLinkActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val link = intent.data
        val code = if (intent.action == Intent.ACTION_VIEW && link?.scheme == "moloshare" &&
            link.authority == "remote" && link.path.orEmpty().let { it.isEmpty() || it == "/" } &&
            link.fragment == null && link.queryParameterNames == setOf("code")) {
            link.getQueryParameters("code").singleOrNull()
        } else null
        if (code != null && RemotePairing.parse(code) != null) {
            startActivity(Intent(this, RemoteActivity::class.java).putExtra("remote", code))
        } else {
            Toast.makeText(this, "Use a current Molo Share Remote Control link.", Toast.LENGTH_SHORT).show()
        }
        finish()
    }
}
