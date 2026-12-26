package app.moloshare

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.res.ColorStateList
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Rect
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.text.InputType
import android.view.Gravity
import android.text.format.Formatter
import android.view.View
import android.view.WindowInsets
import android.webkit.MimeTypeMap
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONException
import org.json.JSONObject
import java.io.FileNotFoundException
import java.io.IOException
import java.net.SocketTimeoutException
import javax.net.ssl.SSLException
import java.util.concurrent.Executors

class WorkspaceActivity : Activity() {
    private enum class Tab(val label: String) { SHARED("Shared"), DIRECT("Direct"), DEVICES("Devices") }
    private data class Recipient(val id: String, val label: String, val route: String = "")
    private data class LinkedGroup(val path: List<String>, val edge: JSONObject, val group: JSONObject?)

    private lateinit var connection: WorkspaceConnection
    private lateinit var status: TextView
    private lateinit var feedback: LinearLayout
    private lateinit var progress: ProgressBar
    private lateinit var retry: Button
    private lateinit var viewDirect: Button
    private lateinit var partyName: TextView
    private lateinit var content: LinearLayout
    private lateinit var scroll: ScrollView
    private lateinit var primary: Button
    private var primaryAction: (() -> Unit)? = null
    private val controls = mutableMapOf<Tab, Button>()
    private val worker = Executors.newSingleThreadExecutor()
    private val graphWorker = Executors.newSingleThreadExecutor()
    private val handler = Handler(Looper.getMainLooper())
    private val refresh = Runnable { refresh() }
    private var foreground = false
    private var refreshing = false
    private var loadingGraph = false
    private var busy = false
    private var tab = Tab.SHARED
    private var snapshot: JSONObject? = null
    private var connected = false
    private var graph: JSONObject? = null
    private var graphError: String? = null
    private var graphAt = 0L
    private var rendered: List<Any?>? = null
    private var pendingSave: String? = null
    private var pendingRecipient: Recipient? = null
    private var picking = false
    private var pickOnConnect = false
    private var focusedFile: String? = null
    private var requestedFile: String? = null
    private var seenDirect = emptySet<String>()
    private lateinit var device: Map<String, String>
    private val dark by lazy { Appearance.dark(this) }
    private val accent by lazy { Appearance.accent(this) }
    private val surface by lazy { if (dark) 0xff22212a.toInt() else 0xfffcfbff.toInt() }
    private val border by lazy { if (dark) 0xff383641.toInt() else 0xffdedbe9.toInt() }
    private val selectedFill by lazy { if (dark) 0xff413055.toInt() else 0xffede0fc.toInt() }

    override fun onCreate(savedInstanceState: Bundle?) {
        setTheme(Appearance.theme(this))
        super.onCreate(savedInstanceState)
        Appearance.applyBars(this)
        val address = intent.data
        val id = intent.getStringExtra("deviceId")
        val name = intent.getStringExtra("deviceName")
        if (address == null || id == null || name == null) {
            finish()
            return
        }
        device = mapOf("X-Molo-Device" to id, "X-Molo-Device-Name" to name)
        connection = WorkspaceConnection(applicationContext, address, device)
        tab = savedInstanceState?.getString("tab")?.let(Tab::valueOf) ?: Tab.SHARED
        requestedFile = savedInstanceState?.getString("directFile")
            ?: intent.getStringExtra("directFile")?.takeIf(String::isNotBlank)
        if (requestedFile != null) tab = Tab.DIRECT
        pendingSave = savedInstanceState?.getString("file")
        picking = savedInstanceState?.getBoolean("picking") == true
        pickOnConnect = savedInstanceState?.getBoolean("pickOnConnect") ?: intent.getBooleanExtra("pick", false)
        savedInstanceState?.getString("recipient")?.let {
            pendingRecipient = Recipient(it, "", savedInstanceState.getString("route").orEmpty())
        }
        setContentView(buildScreen())
        render()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString("tab", tab.name)
        outState.putString("file", pendingSave)
        outState.putString("recipient", pendingRecipient?.id)
        outState.putString("route", pendingRecipient?.route)
        outState.putBoolean("picking", picking)
        outState.putBoolean("pickOnConnect", pickOnConnect)
        outState.putString("directFile", requestedFile ?: focusedFile)
    }

    override fun onStart() {
        super.onStart()
        foreground = true
        if (::connection.isInitialized) refresh()
    }

    override fun onStop() {
        foreground = false
        handler.removeCallbacks(refresh)
        super.onStop()
    }

    override fun onDestroy() {
        worker.shutdown()
        graphWorker.shutdown()
        super.onDestroy()
    }

    private fun buildScreen(): View {
        val screen = column().apply {
            gravity = Gravity.CENTER_HORIZONTAL
            setBackgroundColor(Appearance.canvas(this@WorkspaceActivity))
        }
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false)
            screen.setOnApplyWindowInsetsListener { view, insets ->
                val safe = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
                view.setPadding(safe.left, safe.top, safe.right, safe.bottom)
                insets
            }
        }
        val pageBody = object : LinearLayout(this) {
            override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
                val width = minOf(MeasureSpec.getSize(widthMeasureSpec), dp(680))
                super.onMeasure(MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY), heightMeasureSpec)
            }
        }.apply { orientation = LinearLayout.VERTICAL }
        screen.addView(pageBody, LinearLayout.LayoutParams(-1, -1))
        val header = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(18), dp(8), dp(18), dp(12))
        }
        val back = control("‹", ::finish).apply {
            contentDescription = "Back"
            textSize = 26f
            setPadding(0, 0, 0, dp(3))
        }
        header.addView(back, LinearLayout.LayoutParams(dp(48), dp(48)))
        val heading = column().apply { setPadding(dp(14), 0, 0, 0) }
        heading.addView(sectionTitle("Workspaces", 26))
        partyName = label("", 13).apply { visibility = View.GONE }
        heading.addView(partyName)
        header.addView(heading, LinearLayout.LayoutParams(0, -2, 1f))
        pageBody.addView(header)

        val tabs = LinearLayout(this).apply {
            background = shape(surface, 17, border)
            setPadding(dp(4), dp(4), dp(4), dp(4))
        }
        for (page in Tab.entries) {
            val button = control(page.label) {
                if (tab == page) return@control
                tab = page
                if (connected && !busy) message("")
                scroll.scrollTo(0, 0)
                render()
                if (page != Tab.SHARED) refreshGraph()
            }
            button.setPadding(dp(3), 0, dp(3), 0)
            controls[page] = button
            tabs.addView(button, LinearLayout.LayoutParams(0, -2, 1f))
        }
        pageBody.addView(tabs, margins(horizontal = 18, bottom = 10))
        feedback = column().apply {
            background = shape(surface, 14, border)
            setPadding(dp(12), dp(8), dp(12), dp(8))
        }
        status = label("", 14).apply {
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        progress = ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
            isIndeterminate = true
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }
        retry = control("Try again") { refresh() }.apply { visibility = View.GONE }
        viewDirect = control("View file") {}.apply { visibility = View.GONE }
        feedback.addView(status)
        feedback.addView(progress)
        feedback.addView(retry)
        feedback.addView(viewDirect)
        pageBody.addView(feedback, margins(horizontal = 18, bottom = 8))
        message("Connecting to the party…", working = true)

        content = column().apply { setPadding(dp(18), dp(4), dp(18), dp(14)) }
        scroll = ScrollView(this).apply {
            clipToPadding = false
            addView(content)
        }
        pageBody.addView(scroll, LinearLayout.LayoutParams(-1, 0, 1f))
        primary = control("Share a file") { primaryAction?.invoke() }
        style(primary, accent, if (dark) 0xff25103b.toInt() else Color.WHITE)
        pageBody.addView(primary, margins(horizontal = 18, bottom = 12))
        return screen
    }

    private fun refresh() {
        handler.removeCallbacks(refresh)
        if (!foreground || refreshing || busy) return
        refreshing = true
        retry.isEnabled = false
        worker.execute {
            val state = runCatching { connection.snapshot() }
            runOnUiThread {
                refreshing = false
                if (isDestroyed) return@runOnUiThread
                state.onSuccess {
                    if (snapshot == null || status.tag == "connection") message("")
                    snapshot = it
                    connected = true
                    val direct = it.incomingDirectFiles()
                    val fromNotification = requestedFile
                    val newest = direct.firstOrNull { file -> file.id !in seenDirect }
                    seenDirect = direct.map { file -> file.id }.toSet()
                    if (newest != null && fromNotification == null && !busy) {
                        message(newest.message)
                        viewDirect.visibility = View.VISIBLE
                        viewDirect.setOnClickListener {
                            requestedFile = newest.id
                            tab = Tab.DIRECT
                            message("")
                            render()
                        }
                        requestDirectNotificationPermission()
                    }
                    runCatching { DirectFileNotifications.post(this, intent.data!!, device, direct) }
                }.onFailure {
                    connected = false
                    if (!busy) message(errorText(it), connectionError = true)
                }
                render()
                if (foreground && !busy) handler.postDelayed(refresh, 3000)
                if (state.isSuccess) refreshGraph()
                if (connected && foreground && pickOnConnect && !picking && !busy) {
                    pickOnConnect = false
                    chooseFile(null)
                }
            }
        }
    }

    private fun refreshGraph() {
        if (!foreground || !connected || tab == Tab.SHARED || loadingGraph ||
            (graphAt != 0L && SystemClock.elapsedRealtime() - graphAt < 5000)) return
        loadingGraph = true
        graphAt = SystemClock.elapsedRealtime()
        val requestedAt = graphAt
        graphWorker.execute {
            val result = runCatching { connection.graph() }
            runOnUiThread {
                loadingGraph = false
                if (isDestroyed) return@runOnUiThread
                if (graphAt != requestedAt) {
                    refreshGraph()
                    return@runOnUiThread
                }
                result.onSuccess {
                    graph = it
                    graphError = null
                }.onFailure { graphError = errorText(it) }
                render()
            }
        }
    }

    private fun render() {
        controls.forEach { (page, button) ->
            button.isSelected = page == tab
            style(button, if (page == tab) selectedFill else surface,
                if (page == tab) accent else Appearance.secondary(this))
        }
        val state = snapshot
        val devices = state?.getJSONArray("devices")?.objects().orEmpty()
            .sortedWith(compareBy({ it.getString("name") }, { it.getString("id") }))
        val files = state?.getJSONArray("files")?.objects().orEmpty()
        val me = state?.optString("me")
        val canLink = state?.optBoolean("can_link") == true
        val signature = listOf(tab, state?.optString("name"), me, canLink,
            if (tab == Tab.DEVICES || tab == Tab.DIRECT) devices.map(JSONObject::toString) else null,
            if (tab != Tab.DEVICES) files.filter { it.isNull("recipient") == (tab == Tab.SHARED) }
                .map(JSONObject::toString) else null,
            if (tab != Tab.SHARED) graph?.toString() else null, graphError, connected, busy, picking, requestedFile, focusedFile)
        if (rendered == signature) return
        rendered = signature
        content.removeAllViews()
        partyName.text = if (canLink) "Your party" else state?.optString("name")
        partyName.visibility = if (state == null) View.GONE else View.VISIBLE
        primary.visibility = View.GONE
        if (state == null) return
        val linked = if (tab == Tab.SHARED) emptyList() else linkedGroups()
        when (tab) {
            Tab.SHARED -> {
                section("Shared files", "Everyone in this party can save these files.")
                showFiles(files.filter { it.isNull("recipient") }, "No shared files yet",
                    "Share a file to make it available to the party.", devices, me)
                primaryAction("Share a file") { chooseFile(null) }
            }
            Tab.DIRECT -> {
                val recipients = recipients(devices, me, "") + linked.flatMap { node ->
                    val group = node.group ?: return@flatMap emptyList()
                    recipients(group.getJSONArray("devices").objects(), me, node.path.joinToString(","), group.getString("name"))
                }
                section("Direct files", "Send a file to a specific device in the party.")
                if (recipients.isEmpty()) content.addView(label("Waiting for another device to join this party."))
                if (graphError != null) content.addView(label("Could not refresh linked groups."))
                showFiles(files.filterNot { it.isNull("recipient") }, "No direct files yet",
                    "Files you send or receive directly appear here.", devices, me)
                primaryAction("Send to a device", recipients.isNotEmpty()) { chooseRecipient(recipients) }
            }
            Tab.DEVICES -> {
                section("Connected devices", "Choose a device to send a file directly.")
                if (canLink) primaryAction("Link a group", work = ::linkGroup)
                showDevices(devices, me)
                if (graphError != null) content.addView(label("Could not refresh linked groups."))
                for (node in linked) {
                    val group = node.group
                    val name = group?.getString("name") ?: node.edge.getString("label")
                    content.addView(sectionTitle(name, 18), margins(top = 16))
                    val detail = when {
                        group == null -> "Linked group unavailable"
                        node.edge.isNull("rate") -> "LAN relay"
                        else -> "LAN relay · " + formatSize(node.edge.getLong("rate")) + "/s last transfer"
                    }
                    content.addView(label(detail))
                    if (group != null) showDevices(group.getJSONArray("devices").objects(), me, node.path.joinToString(","))
                    if (canLink && node.path.size == 1) action("Unlink $name") {
                        transfer("Unlinking group…", "Group unlinked.", updateGraph = true) {
                            connection.unlink(node.edge.getString("id"))
                        }
                    }
                }
            }
        }
    }

    private fun showFiles(
        files: List<JSONObject>,
        emptyTitle: String,
        emptyDetail: String,
        devices: List<JSONObject>,
        me: String?,
    ) {
        val list = card()
        if (files.isEmpty()) {
            list.setPadding(dp(16), dp(14), dp(16), dp(14))
            list.addView(sectionTitle(emptyTitle, 16))
            list.addView(label(emptyDetail, 14), margins(top = 3))
        }
        files.forEachIndexed { index, file ->
            if (index != 0) divider(list)
            val name = file.getString("name")
            val sender = file.getString("sender")
            val recipient = file.optString("recipient")
            val audience = when {
                file.isNull("recipient") -> if (file.optString("sender_id") == me) "Shared by you" else "Shared by $sender"
                file.optString("sender_id") != me -> "From $sender"
                else -> devices.firstOrNull { it.optString("id") == recipient }
                    ?.let { "To ${it.getString("name")}" } ?: "Sent by you"
            }
            val save = control("Save") { chooseDestination(file) }.apply {
                contentDescription = "Save $name"
                isEnabled = connected && !busy && !picking
            }
            val id = file.getString("id")
            val row = itemRow(name, "${formatSize(file.getLong("bytes"))} · $audience", save)
            if (id == requestedFile) {
                focusedFile = id
                requestedFile = null
                scroll.post {
                    if (row.isAttachedToWindow) {
                        val bounds = Rect(0, 0, row.width, row.height)
                        content.offsetDescendantRectToMyCoords(row, bounds)
                        scroll.smoothScrollTo(0, bounds.top)
                        save.requestFocus()
                    }
                }
            }
            if (id == focusedFile) row.background = shape(selectedFill, 14)
            list.addView(row)
        }
        content.addView(list, margins(top = 8))
    }

    private fun showDevices(devices: List<JSONObject>, me: String?, route: String = "") {
        if (devices.isEmpty()) return
        val list = card()
        devices.forEachIndexed { index, device ->
            if (index != 0) divider(list)
            val id = device.getString("id")
            val name = device.getString("name")
            val detail = when {
                id == me -> "This device"
                !device.getBoolean("can_receive") -> "Browsing files"
                device.isNull("rate") -> "Available to receive"
                else -> formatSize(device.getLong("rate")) + "/s last transfer"
            }
            val send = if (id == me || !device.getBoolean("can_receive")) null else {
                control("Send") { chooseFile(Recipient(id, name, route)) }.apply {
                    contentDescription = "Send to $name"
                    isEnabled = connected && !busy && !picking
                }
            }
            list.addView(itemRow(name, detail, send))
        }
        content.addView(list, margins(top = 8))
    }

    private fun linkedGroups(): List<LinkedGroup> = buildList {
        fun branch(group: JSONObject, path: List<String>, visited: Set<String>) {
            val seen = visited + group.getString("id")
            for (edge in group.getJSONArray("links").objects()) {
                val route = path + edge.getString("id")
                val child = edge.optJSONObject("group")?.takeUnless { it.getString("id") in seen }
                add(LinkedGroup(route, edge, child))
                if (child != null) branch(child, route, seen)
            }
        }
        graph?.let { branch(it, emptyList(), emptySet()) }
    }

    private fun recipients(devices: List<JSONObject>, me: String?, route: String, group: String = "") =
        devices.filter { it.getString("id") != me && it.getBoolean("can_receive") }.map {
            val name = it.getString("name")
            Recipient(it.getString("id"), if (group.isEmpty()) name else "$name · $group", route)
        }

    private fun chooseRecipient(recipients: List<Recipient>) {
        AlertDialog.Builder(this).setTitle("Send to a device")
            .setItems(recipients.map(Recipient::label).toTypedArray()) { _, index -> chooseFile(recipients[index]) }
            .setNegativeButton("Cancel", null).show()
    }

    private fun chooseFile(recipient: Recipient?) {
        pendingRecipient = recipient
        launchPicker(Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*"), SEND)
    }

    private fun chooseDestination(file: JSONObject) {
        val name = file.getString("name")
        val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())
        pendingSave = file.getString("id")
        launchPicker(Intent(Intent.ACTION_CREATE_DOCUMENT).setType(mime ?: "application/octet-stream")
            .putExtra(Intent.EXTRA_TITLE, name), SAVE)
    }

    private fun launchPicker(intent: Intent, request: Int) {
        runCatching {
            startActivityForResult(intent.addCategory(Intent.CATEGORY_OPENABLE), request)
            picking = true
            render()
        }.onFailure {
            pendingSave = null
            pendingRecipient = null
            message("Android could not open the file picker.")
        }
    }

    @Deprecated("Uses the Android document picker result")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != SAVE && requestCode != SEND) return
        picking = false
        val file = pendingSave
        val recipient = pendingRecipient
        pendingSave = null
        pendingRecipient = null
        val uri = data?.data
        if (resultCode != RESULT_OK || uri == null) {
            render()
            return
        }
        when (requestCode) {
            SEND -> transfer("Sending file…", if (recipient == null) "File shared." else "File sent.") {
                connection.send(uri, recipient?.id, recipient?.route)
            }
            SAVE -> if (file != null) transfer("Saving file…", "File saved.") { connection.save(file, uri) }
        }
    }

    private fun linkGroup() {
        val input = EditText(this).apply {
            hint = "Workspace invite link"
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            setSingleLine()
        }
        val dialog = AlertDialog.Builder(this).setTitle("Link a group").setView(input)
            .setNegativeButton("Cancel", null).setPositiveButton("Link", null).create()
        dialog.setOnShowListener {
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
                val address = input.text.toString().trim()
                if (address.isEmpty()) input.error = "Enter a workspace invite link."
                else {
                    dialog.dismiss()
                    transfer("Linking group…", "Group linked.", updateGraph = true) { connection.link(address) }
                }
            }
        }
        dialog.show()
    }

    private fun transfer(start: String, success: String, updateGraph: Boolean = false, work: () -> Unit) {
        if (busy) return
        busy = true
        message(start, working = true)
        render()
        worker.execute {
            val result = runCatching(work)
            runOnUiThread {
                if (isDestroyed) return@runOnUiThread
                busy = false
                if (updateGraph) graphAt = 0L
                message(result.exceptionOrNull()?.let(::errorText) ?: success)
                render()
                refresh()
            }
        }
    }

    private fun message(text: String, connectionError: Boolean = false, working: Boolean = false) {
        status.text = text
        status.tag = if (connectionError) "connection" else null
        feedback.visibility = if (text.isEmpty()) View.GONE else View.VISIBLE
        progress.visibility = if (working) View.VISIBLE else View.GONE
        retry.visibility = if (connectionError) View.VISIBLE else View.GONE
        retry.isEnabled = !refreshing
        viewDirect.visibility = View.GONE
    }

    private fun requestDirectNotificationPermission() {
        if (Build.VERSION.SDK_INT < 33 || checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED) return
        val settings = getSharedPreferences("molo-downloads", MODE_PRIVATE)
        if (settings.getBoolean("asked", false)) return
        settings.edit().putBoolean("asked", true).apply()
        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 3)
    }

    private fun errorText(error: Throwable): String = when (val cause = (error as? PartyRouteException)?.cause ?: error) {
        is ShareStatusException -> when (cause.status) {
            401, 403, 404 -> "This party is unavailable. Go back and scan the host’s current party invite."
            else -> cause.message.orEmpty()
        }
        is SSLException -> "Android could not verify the host’s HTTPS certificate. Join with the Windows app’s party QR."
        is SocketTimeoutException -> "The host did not respond. Keep Molo Share open on Windows and check that both devices are on the same Wi-Fi."
        is FileNotFoundException -> "Android could not open the selected file. Choose it again."
        is JSONException -> "The host returned an unreadable workspace response. Update the Windows app and rejoin the party."
        is SecurityException -> "Android denied access to the selected file or network."
        is IOException -> "Android could not reach the party or finish the transfer. Check the host and Wi-Fi, then try again."
        else -> "Android could not complete this action. Reopen Workspaces and try again."
    }

    private fun action(text: String, enabled: Boolean = true, description: String? = null, work: () -> Unit) {
        content.addView(control(text, work).apply {
            isEnabled = enabled && connected && !busy && !picking
            contentDescription = description
        }, margins(top = 8))
    }

    private fun primaryAction(text: String, enabled: Boolean = true, work: () -> Unit) {
        primaryAction = work
        primary.text = text
        primary.visibility = View.VISIBLE
        primary.isEnabled = enabled && connected && !busy && !picking
    }

    private fun section(title: String, detail: String) {
        content.addView(sectionTitle(title, 22))
        content.addView(label(detail, 14), margins(top = 3, bottom = 8))
    }

    private fun sectionTitle(title: String, size: Int) = label(title, size, bold = true).apply {
        if (Build.VERSION.SDK_INT >= 28) isAccessibilityHeading = true
    }

    private fun itemRow(title: String, detail: String, action: Button? = null) = LinearLayout(this).apply {
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(14), dp(10), dp(10), dp(10))
        val text = column()
        text.addView(label(title, 16, bold = true))
        text.addView(label(detail, 13), margins(top = 3))
        addView(text, LinearLayout.LayoutParams(0, -2, 1f))
        if (action != null) addView(action, LinearLayout.LayoutParams(-2, -2).apply { marginStart = dp(8) })
    }

    private fun card() = column().apply { background = shape(surface, 16, border) }

    private fun divider(list: LinearLayout) {
        list.addView(View(this).apply { setBackgroundColor(border) },
            LinearLayout.LayoutParams(-1, dp(1)).apply { marginStart = dp(14); marginEnd = dp(14) })
    }

    private fun control(text: String, work: () -> Unit) = Button(this).apply {
        this.text = text
        minHeight = dp(48)
        minimumHeight = dp(48)
        minimumWidth = 0
        minWidth = 0
        setPadding(dp(12), dp(4), dp(12), dp(4))
        setOnClickListener { work() }
        style(this, selectedFill, accent)
    }

    private fun style(button: Button, fill: Int, ink: Int) {
        button.textSize = 14f
        button.typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        button.background = RippleDrawable(
            ColorStateList.valueOf(if (dark) 0x28ffffff else 0x236928d5),
            shape(fill, 13), null,
        )
        button.setTextColor(ColorStateList(
            arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf()),
            intArrayOf(ink and 0x00ffffff or 0x70000000, ink),
        ))
    }

    private fun shape(fill: Int, radius: Int, stroke: Int? = null) = GradientDrawable().apply {
        setColor(fill)
        cornerRadius = dp(radius).toFloat()
        if (stroke != null) setStroke(dp(1), stroke)
    }

    private fun margins(horizontal: Int = 0, top: Int = 0, bottom: Int = 0) =
        LinearLayout.LayoutParams(-1, -2).apply {
            setMargins(dp(horizontal), dp(top), dp(horizontal), dp(bottom))
        }

    private fun column() = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
    private fun formatSize(bytes: Long) = Formatter.formatShortFileSize(this, bytes)
    private fun label(text: String, size: Int = 15, bold: Boolean = false) = TextView(this).apply {
        this.text = text
        textSize = size.toFloat()
        setTextColor(if (bold) Appearance.foreground(this@WorkspaceActivity) else Appearance.secondary(this@WorkspaceActivity))
        if (bold) setTypeface(typeface, Typeface.BOLD)
    }

    private companion object {
        const val SEND = 1
        const val SAVE = 2
    }
}
