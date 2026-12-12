package nz.tsundoku.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.People
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/** A novel's glossary: the names its translations use. Edits apply to later translations. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NamesScreen(backend: Backend, navigator: Navigator, key: String) {
    val names = rememberLoader(backend, key, refreshOn = setOf(Change.Library)) { call<List<NameView>> { names(key) } }
    val (scope, snackbar) = rememberActions()
    var editing by remember { mutableStateOf<NameView?>(null) }

    fun save(original: String, english: String?, part: String) {
        scope.act(snackbar, then = { names.reload() }) {
            backend.perform { setName(key, original, english, part) }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = { BackButton { navigator.back() } },
                title = { Text("Names") },
                actions = {
                    IconButton(onClick = { editing = NameView("", "", "unknown", 0, true) }) {
                        Icon(Icons.Outlined.Add, contentDescription = "Add a name")
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Loaded(names, Modifier.padding(padding)) { list ->
            if (list.isEmpty()) {
                Message(
                    "No names yet",
                    "Names found while translating appear here. You can also add them by hand.",
                    Modifier.padding(padding),
                    icon = Icons.Outlined.People,
                )
                return@Loaded
            }
            LazyColumn(Modifier.fillMaxSize().padding(padding)) {
                items(list, key = { it.original }) { name ->
                    ListItem(
                        modifier = Modifier.clickable { editing = name },
                        headlineContent = { Text("${name.original} → ${name.english}") },
                        supportingContent = {
                            Text(
                                listOf(
                                    name.part,
                                    if (name.manual) "set by hand" else "${name.votes} votes",
                                ).joinToString(" · "),
                            )
                        },
                    )
                }
            }
        }
    }

    editing?.let { name ->
        var original by remember(name) { mutableStateOf(name.original) }
        var english by remember(name) { mutableStateOf(name.english) }
        var part by remember(name) { mutableStateOf(name.part) }
        val isNew = name.original.isEmpty()
        AlertDialog(
            onDismissRequest = { editing = null },
            title = { Text(if (isNew) "Add a Name" else "Edit Name") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (isNew) {
                        OutlinedTextField(
                            value = original,
                            onValueChange = { original = it },
                            label = { Text("Original") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        NameEditor("", english, part, onEnglish = { english = it }, onPart = { part = it })
                    } else {
                        NameEditor(original, english, part, onEnglish = { english = it }, onPart = { part = it })
                    }
                }
            },
            confirmButton = {
                TextButton(
                    enabled = original.isNotBlank() && english.isNotBlank(),
                    onClick = {
                        editing = null
                        save(original, english, part)
                    },
                ) { Text("Save") }
            },
            dismissButton = {
                if (!isNew) {
                    TextButton(onClick = {
                        editing = null
                        save(original, null, part)
                    }) { Text("Remove") }
                }
                TextButton(onClick = { editing = null }) { Text("Cancel") }
            },
        )
    }
}
