package com.azip.app

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.view.View
import android.view.ViewGroup
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.LinearLayout
import android.widget.Spinner
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.documentfile.provider.DocumentFile
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import uniffi.rust_compressor.ffiCompress
import uniffi.rust_compressor.ffiDecompress

/**
 * A-Zip (Android) file manager.
 *
 * You pick a root folder once (Storage Access Framework; the permission is
 * persisted), then browse it like a file manager. Select a file (tap) or a
 * folder (long-press), then:
 *  - Kompres   -> archives the selection into the current folder as `.rcz`
 *  - Ekstrak   -> extracts a selected `.rcz` into the current folder
 *  - Salin     -> copies the selection to the chosen destination folder
 *  - Pindah    -> copies, then deletes the original
 *
 * Compression runs in the Rust core (UniFFI), which needs real filesystem
 * paths, so selections are copied to the app cache first and results copied
 * back out. Copy/move between documents streams directly, no cache needed.
 */
class MainActivity : ComponentActivity() {

    private val navStack = mutableListOf<DocumentFile>()
    private var entries: List<DocumentFile> = emptyList()
    private var selected: DocumentFile? = null
    private var destTreeUri: Uri? = null
    private var busy = false

    private lateinit var breadcrumbView: TextView
    private lateinit var rootLabel: TextView
    private lateinit var destLabel: TextView
    private lateinit var selectedLabel: TextView
    private lateinit var levelSpinner: Spinner
    private lateinit var recycler: RecyclerView
    private lateinit var statusView: TextView
    private val actionButtons = mutableListOf<Button>()

    private val pickRoot = registerForActivityResult(
        ActivityResultContracts.OpenDocumentTree()
    ) { uri ->
        if (uri != null) {
            grantPersisted(uri)
            val root = DocumentFile.fromTreeUri(this, uri)
            if (root != null) {
                navStack.clear()
                navStack.add(root)
                selected = null
                rootLabel.text = "Folder: ${displayName(uri)}"
                loadCurrent()
            }
        }
    }

    private val pickDest = registerForActivityResult(
        ActivityResultContracts.OpenDocumentTree()
    ) { uri ->
        if (uri != null) {
            grantPersisted(uri)
            destTreeUri = uri
            destLabel.text = "Tujuan salin/pindah: ${displayName(uri)}"
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val pad = (16 * resources.displayMetrics.density).toInt()
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, pad, pad, pad)
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        }

        root.addView(TextView(this).apply {
            text = "A-Zip File Manager"
            textSize = 20f
        })

        val pickRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        pickRow.addView(Button(this).apply {
            text = "Pilih folder"
            setOnClickListener { pickRoot.launch(null) }
        })
        pickRow.addView(Button(this).apply {
            text = "Folder tujuan"
            setOnClickListener { pickDest.launch(null) }
        })
        pickRow.addView(Button(this).apply {
            text = "Kembali"
            setOnClickListener {
                if (navStack.size > 1) {
                    navStack.removeAt(navStack.size - 1)
                    selected = null
                    loadCurrent()
                }
            }
        })
        root.addView(pickRow)

        rootLabel = TextView(this).apply { text = "Folder: (belum dipilih)" }
        destLabel = TextView(this).apply { text = "Tujuan salin/pindah: (belum dipilih)" }
        breadcrumbView = TextView(this)
        root.addView(rootLabel)
        root.addView(destLabel)
        root.addView(breadcrumbView)

        levelSpinner = Spinner(this).apply {
            adapter = ArrayAdapter(
                this@MainActivity,
                android.R.layout.simple_spinner_dropdown_item,
                listOf("Level 1 (tercepat)", "Level 3 (seimbang)", "Level 7", "Level 13", "Level 19 (maksimal)")
            )
            setSelection(1)
        }
        root.addView(levelSpinner)

        recycler = RecyclerView(this).apply {
            layoutManager = LinearLayoutManager(this@MainActivity)
            adapter = EntryAdapter()
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f
            )
        }
        root.addView(recycler)

        selectedLabel = TextView(this).apply { text = "Terpilih: -" }
        root.addView(selectedLabel)

        val actions = android.widget.GridLayout(this).apply { columnCount = 2 }
        listOf("Kompres", "Ekstrak", "Salin ke tujuan", "Pindah ke tujuan").forEachIndexed { idx, label ->
            val b = Button(this).apply {
                text = label
                layoutParams = android.widget.GridLayout.LayoutParams().apply {
                    columnSpec = android.widget.GridLayout.spec(idx % 2, 1f)
                    rowSpec = android.widget.GridLayout.spec(idx / 2, 1f)
                    width = 0
                }
                setOnClickListener {
                    when (idx) {
                        0 -> doCompress()
                        1 -> doExtract()
                        2 -> doCopy(move = false)
                        else -> doCopy(move = true)
                    }
                }
            }
            actionButtons.add(b)
            actions.addView(b)
        }
        root.addView(actions)

        statusView = TextView(this).apply {
            text = "Pilih folder dulu. Tap file untuk memilih, tap folder untuk membuka, long-press folder untuk memilihnya."
            textSize = 14f
        }
        root.addView(statusView)

        setContentView(root)
    }

    // -- navigation / selection ------------------------------------------------

    private inner class EntryAdapter : RecyclerView.Adapter<EntryVH>() {
        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): EntryVH {
            val tv = TextView(this@MainActivity).apply {
                layoutParams = ViewGroup.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                )
                val p = (14 * resources.displayMetrics.density).toInt()
                setPadding(p, p, p, p)
                textSize = 16f
            }
            return EntryVH(tv)
        }

        override fun getItemCount(): Int = entries.size

        override fun onBindViewHolder(holder: EntryVH, position: Int) {
            val doc = entries[position]
            val isSel = doc.uri == selected?.uri
            holder.textView.text = if (doc.isDirectory) {
                "[Folder] ${doc.name ?: "?"}"
            } else {
                "${doc.name ?: "?"}  (${formatSize(doc.length())})"
            }
            holder.textView.setBackgroundColor(
                if (isSel) 0xFF1F6FEB.toInt() else 0x00000000
            )
            holder.itemView.setOnClickListener {
                if (doc.isDirectory) {
                    navStack.add(doc)
                    selected = null
                    loadCurrent()
                } else {
                    select(doc)
                }
            }
            holder.itemView.setOnLongClickListener {
                if (doc.isDirectory) {
                    select(doc)
                    true
                } else {
                    false
                }
            }
        }
    }

    private inner class EntryVH(val textView: TextView) :
        RecyclerView.ViewHolder(textView)

    private fun select(doc: DocumentFile) {
        selected = doc
        selectedLabel.text = "Terpilih: ${doc.name ?: "?"}${if (doc.isDirectory) " (folder)" else ""}"
        recycler.adapter?.notifyDataSetChanged()
    }

    private fun loadCurrent() {
        val current = navStack.lastOrNull() ?: return
        breadcrumbView.text = navStack.joinToString(" / ") { it.name ?: "?" }
        Thread {
            try {
                val files = current.listFiles().sortedWith(
                    compareBy<DocumentFile>({ !it.isDirectory }, { (it.name ?: "").lowercase() })
                )
                runOnUiThread {
                    entries = files
                    recycler.adapter?.notifyDataSetChanged()
                }
            } catch (e: Exception) {
                runOnUiThread { setStatus("Gagal membaca folder: ${e.message}") }
            }
        }.start()
    }

    // -- actions ---------------------------------------------------------------

    private fun level(): Int = listOf(1, 3, 7, 13, 19)[levelSpinner.selectedItemPosition]

    private fun currentDir(): DocumentFile? = navStack.lastOrNull()

    private fun doCompress() {
        val doc = selected ?: return setStatus("Pilih file/folder dulu (tap file, long-press folder).")
        val parent = currentDir() ?: return setStatus("Pilih folder dulu.")
        val lvl = level()
        runBusy("Mengompres ${doc.name}…") {
            val tag = sanitize(doc.name ?: "arsip")
            val cacheIn = File(cacheDir, "in-$tag")
            if (doc.isDirectory) {
                copyDocumentTreeToCache(doc, cacheIn)
            } else {
                copyUriToFile(doc.uri, cacheIn)
            }
            val cacheOut = File(cacheDir, "$tag.rcz")
            if (cacheOut.exists()) cacheOut.delete()
            val stats = ffiCompress(cacheIn.absolutePath, cacheOut.absolutePath, lvl)
            copyFileToDocument(cacheOut, parent)
            cacheIn.deleteRecursively()
            cacheOut.delete()
            "Kompres selesai: ${doc.name}.rcz " +
                "(${stats.inputSize} -> ${stats.outputSize} byte, ${stats.elapsedMs} ms)"
        }
    }

    private fun doExtract() {
        val doc = selected ?: return setStatus("Pilih file .rcz dulu.")
        val name = doc.name ?: ""
        if (doc.isDirectory || !name.endsWith(".rcz")) {
            return setStatus("Ekstrak hanya untuk file .rcz.")
        }
        val parent = currentDir() ?: return setStatus("Pilih folder dulu.")
        runBusy("Mengekstrak $name…") {
            val cacheIn = File(cacheDir, "in-${sanitize(name)}")
            copyUriToFile(doc.uri, cacheIn)
            val cacheOut = File(cacheDir, sanitize(name.removeSuffix(".rcz")))
            if (cacheOut.exists()) cacheOut.deleteRecursively()
            val stats = ffiDecompress(cacheIn.absolutePath, cacheOut.absolutePath)
            copyFileToDocument(cacheOut, parent)
            cacheIn.delete()
            cacheOut.deleteRecursively()
            "Ekstrak selesai: ${stats.outputSize} byte hasil (${stats.elapsedMs} ms)"
        }
    }

    private fun doCopy(move: Boolean) {
        val doc = selected ?: return setStatus("Pilih file/folder dulu.")
        val destUri = destTreeUri ?: return setStatus("Pilih folder tujuan dulu (tombol Folder tujuan).")
        val destRoot = DocumentFile.fromTreeUri(this, destUri)
            ?: return setStatus("Folder tujuan tidak valid.")
        runBusy("${if (move) "Memindah" else "Menyalin"} ${doc.name}…") {
            copyDocumentToDocument(doc, destRoot)
            if (move) {
                val deleted = doc.delete()
                if (!deleted) {
                    return@runBusy "Tersalin ke tujuan, tapi file asli gagal dihapus."
                }
            }
            if (move) "Pindah selesai: ${doc.name}" else "Salin selesai: ${doc.name}"
        }
    }

    private fun runBusy(workingText: String, block: () -> String) {
        if (busy) {
            setStatus("Sedang sibuk, tunggu operasi sebelumnya selesai.")
            return
        }
        busy = true
        actionButtons.forEach { it.isEnabled = false }
        setStatus(workingText)
        Thread {
            try {
                val result = block()
                runOnUiThread {
                    setStatus(result)
                    selected = null
                    selectedLabel.text = "Terpilih: -"
                    loadCurrent()
                }
            } catch (e: Exception) {
                runOnUiThread { setStatus("Gagal: ${e.message ?: e.toString()}") }
            } finally {
                runOnUiThread {
                    busy = false
                    actionButtons.forEach { it.isEnabled = true }
                }
            }
        }.start()
    }

    // -- copy helpers ------------------------------------------------------------

    private fun copyUriToFile(uri: Uri, dest: File) {
        dest.parentFile?.mkdirs()
        contentResolver.openInputStream(uri)!!.use { input ->
            FileOutputStream(dest).use { output -> input.copyTo(output) }
        }
    }

    private fun copyFileToUri(src: File, uri: Uri) {
        contentResolver.openOutputStream(uri, "wt")!!.use { output ->
            FileInputStream(src).use { input -> input.copyTo(output) }
        }
    }

    private fun copyFileToDocument(src: File, parent: DocumentFile) {
        if (src.isDirectory) {
            val dir = parent.createDirectory(src.name)
                ?: throw IllegalStateException("Gagal membuat folder ${src.name} di tujuan")
            src.listFiles()?.forEach { copyFileToDocument(it, dir) }
        } else {
            val doc = parent.createFile("application/octet-stream", src.name)
                ?: throw IllegalStateException("Gagal membuat file ${src.name} di tujuan")
            copyFileToUri(src, doc.uri)
        }
    }

    private fun copyDocumentToDocument(src: DocumentFile, parent: DocumentFile) {
        if (src.isDirectory) {
            val dir = parent.createDirectory(src.name ?: "folder")
                ?: throw IllegalStateException("Gagal membuat folder ${src.name} di tujuan")
            src.listFiles().forEach { copyDocumentToDocument(it, dir) }
        } else {
            val doc = parent.createFile("application/octet-stream", src.name ?: "file")
                ?: throw IllegalStateException("Gagal membuat file ${src.name} di tujuan")
            contentResolver.openInputStream(src.uri)!!.use { input ->
                contentResolver.openOutputStream(doc.uri, "wt")!!.use { output ->
                    input.copyTo(output)
                }
            }
        }
    }

    private fun copyDocumentTreeToCache(src: DocumentFile, dest: File) {
        if (src.isDirectory) {
            dest.mkdirs()
            src.listFiles().forEach { child ->
                copyDocumentTreeToCache(child, File(dest, sanitize(child.name ?: "item")))
            }
        } else {
            copyUriToFile(src.uri, dest)
        }
    }

    // -- misc --------------------------------------------------------------------

    private fun grantPersisted(uri: Uri) {
        try {
            contentResolver.takePersistableUriPermission(
                uri,
                Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
            )
        } catch (_: Exception) {
            // Some providers do not offer persisted grants; session still works.
        }
    }

    private fun displayName(uri: Uri): String {
        var name: String? = null
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) name = c.getString(0)
        }
        return name ?: uri.lastPathSegment ?: "folder"
    }

    private fun sanitize(name: String): String =
        name.replace(Regex("[^A-Za-z0-9._-]"), "_").ifEmpty { "item" }

    private fun formatSize(bytes: Long): String = when {
        bytes <= 0 -> "?"
        bytes < 1024 -> "$bytes B"
        bytes < 1024 * 1024 -> "${bytes / 1024} KB"
        bytes < 1024L * 1024 * 1024 -> "${bytes * 10 / (1024 * 1024)}.${(bytes * 10 / (1024 * 1024)) % 10} MB"
        else -> "${bytes / (1024 * 1024)} MB"
    }

    private fun setStatus(text: String) {
        statusView.text = text
    }
}
