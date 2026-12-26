package com.azip.app

import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.view.ViewGroup
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.LinearLayout
import android.widget.Spinner
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import uniffi.rust_compressor.ffiCompress
import uniffi.rust_compressor.ffiDecompress

/**
 * A-Zip (Android): single-file compress/decompress through the Rust core.
 *
 * Android has no direct file paths for user-picked files (Storage Access
 * Framework), so the picked file is copied into the app cache, processed by
 * the Rust core there, and the result copied back to the chosen destination.
 * Folder support on Android is planned; this version handles one file.
 */
class MainActivity : ComponentActivity() {

    private var inputUri: Uri? = null
    private var outputUri: Uri? = null
    private var derivedOutputName: String = ""

    private lateinit var modeSpinner: Spinner
    private lateinit var levelSpinner: Spinner
    private lateinit var inputLabel: TextView
    private lateinit var outputLabel: TextView
    private lateinit var runButton: Button
    private lateinit var statusView: TextView

    private val pickInput = registerForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri != null) {
            inputUri = uri
            outputUri = null
            derivedOutputName = deriveOutputName(displayName(uri))
            refreshLabels()
        }
    }

    private val pickOutput = registerForActivityResult(
        ActivityResultContracts.CreateDocument("application/octet-stream")
    ) { uri ->
        if (uri != null) {
            outputUri = uri
            refreshLabels()
            runOperation()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            val pad = (24 * resources.displayMetrics.density).toInt()
            setPadding(pad, pad, pad, pad)
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        }

        root.addView(TextView(this).apply {
            text = "A-Zip"
            textSize = 22f
        })

        root.addView(TextView(this).apply {
            text = "Kompres / dekompresi satu file (hasil diverifikasi hash). " +
                "Folder belum didukung di versi Android ini."
            textSize = 14f
        })

        modeSpinner = Spinner(this).apply {
            adapter = ArrayAdapter(
                this@MainActivity,
                android.R.layout.simple_spinner_dropdown_item,
                listOf("Kompres", "Dekompresi")
            )
        }
        root.addView(modeSpinner)

        levelSpinner = Spinner(this).apply {
            adapter = ArrayAdapter(
                this@MainActivity,
                android.R.layout.simple_spinner_dropdown_item,
                listOf("Level 1 (tercepat)", "Level 3 (seimbang)", "Level 7", "Level 13", "Level 19 (maksimal)")
            )
            setSelection(1)
        }
        root.addView(levelSpinner)

        inputLabel = TextView(this)
        outputLabel = TextView(this)
        root.addView(inputLabel)
        root.addView(outputLabel)

        val pickButton = Button(this).apply {
            text = "Pilih file input"
            setOnClickListener { pickInput.launch(arrayOf("*/*")) }
        }
        root.addView(pickButton)

        runButton = Button(this).apply {
            text = "Pilih tujuan & jalankan"
            setOnClickListener {
                if (inputUri == null) {
                    setStatus("Pilih file input dulu.")
                } else {
                    pickOutput.launch(derivedOutputName.ifEmpty { "output.rcz" })
                }
            }
        }
        root.addView(runButton)

        statusView = TextView(this).apply { textSize = 14f }
        root.addView(statusView)

        setContentView(root)
        refreshLabels()
    }

    private fun isCompress(): Boolean = modeSpinner.selectedItemPosition == 0

    private fun level(): Int = listOf(1, 3, 7, 13, 19)[levelSpinner.selectedItemPosition]

    private fun deriveOutputName(inputName: String): String =
        if (isCompress()) {
            "$inputName.rcz"
        } else if (inputName.endsWith(".rcz")) {
            inputName.dropLast(4)
        } else {
            "$inputName.out"
        }

    private fun refreshLabels() {
        val inName = inputUri?.let { displayName(it) }
        inputLabel.text = "Input: ${inName ?: "(belum dipilih)"}"
        derivedOutputName = inName?.let { deriveOutputName(it) } ?: ""
        val outName = outputUri?.let { displayName(it) }
        outputLabel.text = "Output: ${outName ?: derivedOutputName.ifEmpty { "(belum dipilih)" }}"
    }

    private fun setStatus(text: String) {
        statusView.text = text
    }

    private fun displayName(uri: Uri): String {
        var name: String? = null
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                name = c.getString(0)
            }
        }
        return name ?: uri.lastPathSegment ?: "file"
    }

    private fun sanitize(name: String): String =
        name.replace(Regex("[^A-Za-z0-9._-]"), "_").ifEmpty { "output" }

    private fun runOperation() {
        val source = inputUri ?: return
        val dest = outputUri ?: return
        val compress = isCompress()
        val lvl = level()
        runButton.isEnabled = false
        setStatus("Memproses…")

        Thread {
            var cacheIn: File? = null
            var cacheOut: File? = null
            try {
                val stamp = System.currentTimeMillis()
                cacheIn = File(cacheDir, "input-$stamp")
                contentResolver.openInputStream(source)!!.use { input ->
                    FileOutputStream(cacheIn).use { output -> input.copyTo(output) }
                }
                cacheOut = File(cacheDir, sanitize(derivedOutputName.ifEmpty { "output" }))
                if (cacheOut.exists()) cacheOut.delete()

                val stats = if (compress) {
                    ffiCompress(cacheIn.absolutePath, cacheOut.absolutePath, lvl)
                } else {
                    ffiDecompress(cacheIn.absolutePath, cacheOut.absolutePath)
                }

                contentResolver.openOutputStream(dest, "wt")!!.use { output ->
                    FileInputStream(cacheOut).use { input -> input.copyTo(output) }
                }

                val inSize = stats.inputSize.toDouble()
                val saved = if (inSize > 0) (1.0 - stats.outputSize.toDouble() / inSize) * 100 else 0.0
                val text = "Selesai.\nUkuran ${stats.inputSize} -> ${stats.outputSize} byte " +
                    "(${String.format("%.1f", saved)}% tersimpan)\n" +
                    "Waktu ${stats.elapsedMs} ms (${String.format("%.1f", stats.throughputMibS)} MiB/s)"
                runOnUiThread { setStatus(text) }
            } catch (e: Exception) {
                runOnUiThread { setStatus("Gagal: ${e.message ?: e.toString()}") }
            } finally {
                cacheIn?.delete()
                cacheOut?.delete()
                runOnUiThread { runButton.isEnabled = true }
            }
        }.start()
    }
}
