package app.termchat

import android.Manifest
import android.app.NotificationManager
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import app.termchat.engine.Account
import app.termchat.engine.silenceDays
import app.termchat.engine.silenceMost
import app.termchat.engine.silenceNeedsStay

private enum class Step { SHOW, WRITE, ASK }

/** ADR-106, "If I go silent": what is on, or its setup. */
@Composable
internal fun Silence(m: Model, a: Account, close: () -> Unit) {
    val context = LocalContext.current
    val warns = {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.areNotificationsEnabled() && nm.getNotificationChannel(CHANNEL_MESSAGES)?.importance != NotificationManager.IMPORTANCE_NONE
    }
    var step by remember { mutableStateOf(if (a.silenceDue() != null) Step.SHOW else Step.WRITE) }
    val draft = remember { a.silenceDraft() }
    val to = remember { mutableStateListOf(*draft.people.filter { it.chosen }.map { it.fingerprint }.toTypedArray()) }
    var text by remember { mutableStateOf(draft.text) }
    var days by remember { mutableStateOf(draft.days) }
    var error by remember { mutableStateOf("") }
    var allowed by remember { mutableStateOf(warns()) }
    val allow = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed = warns() }
    @Suppress("UNUSED_EXPRESSION") m.version

    if (step != Step.SHOW && !m.stay) return Dialog(silenceNeedsStay(), "OK", close)
    if (step != Step.SHOW && !allowed) return SilenceDialog(
        "If I go silent", close,
        "Allow" to {
            allowed = warns()
            if (!allowed && Build.VERSION.SDK_INT >= 33) allow.launch(Manifest.permission.POST_NOTIFICATIONS)
        },
        "Cancel" to close,
    ) { Text("Android does not let termchat.app show notifications, so nothing could warn you a day before the message goes. If Android does not ask, allow them in its settings, also the channel \"New messages\".", style = Tc.mono) }

    when (step) {
        Step.SHOW -> {
            val says = a.silenceSays()
            // Off meanwhile, by another device or because the message went out.
            if (says.isEmpty()) return LaunchedEffect(Unit) { close() }
            val keeps = a.silenceKeeps()
            SilenceDialog(
                "If I go silent", close,
                "Close" to close,
                (if (keeps) "Change" else "Keep it here instead") to { step = Step.WRITE },
                if (keeps) "Turn off" to {
                    runCatching { a.stopSilence() }.onSuccess { close() }.onFailure { error = it.message ?: "$it" }
                    m.changed()
                } else null,
            ) {
                Text(says, style = Tc.mono)
                Problem(error)
            }
        }
        Step.WRITE -> SilenceDialog(
            "If I go silent", close,
            "Next" to { if (to.isEmpty()) error = "Choose at least one contact." else { error = ""; step = Step.ASK } },
            "Cancel" to close,
        ) {
            val most = silenceMost().toInt()
            Text("Tap who gets it: ${to.size} of $most", style = Tc.small)
            if (draft.people.isEmpty()) Text("No contact can get it yet.", style = Tc.small)
            for (p in draft.people) {
                val on = p.fingerprint in to
                Row(
                    Modifier.fillMaxWidth()
                        .toggleable(on, enabled = on || to.size < most, role = Role.Checkbox) { error = ""; if (it) to += p.fingerprint else to -= p.fingerprint }
                        .padding(vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(Modifier.size(12.dp)) { if (on) PixelIcon("check", Tc.lime) }
                    Text(p.name, style = Tc.mono.copy(color = if (on) Tc.lime else if (to.size < most) Tc.text else Tc.dim), modifier = Modifier.padding(start = 8.dp))
                }
            }
            Text("Without me for, in days:", style = Tc.small)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                for (d in silenceDays()) Chip("$d", d == days) { days = d }
            }
            Text("Your words, after the first line:", style = Tc.small)
            Field(text, { text = it }, "Optional", Modifier.fillMaxWidth(), singleLine = false)
            Problem(error)
        }
        Step.ASK -> {
            // A contact that is gone meanwhile: back to the choice.
            val asks = runCatching { a.silenceAsks(to.toList(), text, days) }
                .getOrElse { return LaunchedEffect(Unit) { error = it.message ?: "$it"; step = Step.WRITE } }
            SilenceDialog(
                "Turn it on?", { step = Step.WRITE },
                "Turn on" to {
                    allowed = warns()
                    if (allowed) runCatching { a.keepSilence(to.toList(), text, days) }
                        .onSuccess { step = Step.SHOW }
                        .onFailure { error = it.message ?: "$it"; step = Step.WRITE }
                    m.changed()
                },
                "Back" to { step = Step.WRITE },
            ) { Text(asks, style = Tc.mono) }
        }
    }
}

/** Over any screen: the warning, and what went out. */
@Composable
internal fun SilenceNews(m: Model, a: Account) {
    if (m.silenceLate && !m.silenceHere) return SilenceDialog("Are you here?", m::here, "I am here" to m::here) {
        Text("You were silent for days: the message you left is about to go out.", style = Tc.mono)
    }
    // Read here, or Compose skips this and the window stays after its answer.
    @Suppress("UNUSED_EXPRESSION") m.version
    if (m.silencePutOff) return
    val went = a.silenceWent() ?: return
    var error by remember { mutableStateOf("") }
    SilenceDialog(
        "You were silent", { m.silencePutOff = true },
        "I am back" to { runCatching { a.silenceBack() }.onFailure { error = it.message ?: "$it" }; m.changed() },
        "Do not write" to { a.silenceSeen(); m.changed() },
        "Later" to { m.silencePutOff = true },
    ) {
        Text(went, style = Tc.mono)
        Problem(error)
    }
}

@Composable
private fun Problem(text: String) {
    if (text.isNotEmpty()) Text(text, style = Tc.small.copy(color = Tc.warn))
}

@Composable
private fun SilenceDialog(title: String, close: () -> Unit, vararg buttons: Pair<String, () -> Unit>?, body: @Composable ColumnScope.() -> Unit) = AlertDialog(
    onDismissRequest = close,
    containerColor = Tc.surface,
    shape = corner,
    title = { Text(title, style = Tc.name) },
    text = { Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp), content = body) },
    confirmButton = {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            buttons.filterNotNull().forEachIndexed { i, (label, go) -> Flat(label, color = if (i == 0) Tc.lime else Tc.dim, onClick = go) }
        }
    },
)
