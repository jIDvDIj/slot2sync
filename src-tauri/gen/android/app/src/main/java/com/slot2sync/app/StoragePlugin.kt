package com.slot2sync.app

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.util.Base64
import androidx.activity.result.ActivityResult
import androidx.documentfile.provider.DocumentFile
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

// Native side of `MobileStorage` (src-tauri/src/sync/mobile_storage.rs): `tree` is
// the SAF tree URI granted by the user, `rel` a path relative to it.

private const val OCTET_STREAM = "application/octet-stream"
private const val TMP_SUFFIX = ".slot2sync-tmp"
private const val BAK_SUFFIX = ".slot2sync-bak"

private const val GRANT_FLAGS =
    Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION

private class StorageException(message: String) : Exception(message)

@InvokeArg
class ListArgs {
    lateinit var tree: String
    lateinit var base: String
}

@InvokeArg
class DocArgs {
    lateinit var tree: String
    lateinit var rel: String
}

@InvokeArg
class WriteArgs {
    lateinit var tree: String
    lateinit var rel: String
    lateinit var dataBase64: String
    var mtimeMs: Long? = null
}

@InvokeArg
class CopyArgs {
    lateinit var srcTree: String
    lateinit var srcRel: String
    lateinit var destTree: String
    lateinit var destRel: String
}

@TauriPlugin
class StoragePlugin(private val activity: Activity) : Plugin(activity) {
    private val ctx get() = activity.applicationContext

    // Tauri dispatches commands on the UI thread and SAF calls block on the
    // provider. One thread also serializes the temp/rename steps of writes.
    private val io: ExecutorService = Executors.newSingleThreadExecutor()

    private fun runIo(invoke: Invoke, block: () -> JSObject) {
        io.execute {
            try {
                invoke.resolve(block())
            } catch (e: Exception) {
                invoke.reject("${invoke.command} failed: ${e.message ?: e.javaClass.simpleName}")
            }
        }
    }

    private fun segments(rel: String): List<String> = rel.split('/').filter { it.isNotEmpty() }

    private fun isInternal(name: String) = name.endsWith(TMP_SUFFIX) || name.endsWith(BAK_SUFFIX)

    /** The granted tree root; throws if the grant was revoked or the folder is gone. */
    private fun openTree(tree: String, write: Boolean): DocumentFile {
        val uri = Uri.parse(tree)
        val granted = ctx.contentResolver.persistedUriPermissions.any {
            it.uri == uri && it.isReadPermission && (!write || it.isWritePermission)
        }
        if (!granted) throw StorageException("no persisted permission for folder $tree")
        val root = DocumentFile.fromTreeUri(ctx, uri)
        if (root == null || !root.exists() || !root.canRead() || (write && !root.canWrite())) {
            throw StorageException("folder $tree is not accessible")
        }
        return root
    }

    private fun resolve(root: DocumentFile, rel: String): DocumentFile? {
        var cur = root
        for (seg in segments(rel)) {
            if (!cur.isDirectory) return null
            cur = cur.findFile(seg) ?: return null
        }
        return cur
    }

    private fun resolveFile(root: DocumentFile, rel: String): DocumentFile {
        val doc = resolve(root, rel) ?: throw StorageException("not found: $rel")
        if (!doc.isFile) throw StorageException("not a file: $rel")
        return doc
    }

    private fun ensureDirs(root: DocumentFile, dirs: List<String>, rel: String): DocumentFile {
        var cur = root
        for (seg in dirs) {
            val existing = cur.findFile(seg)
            cur = when {
                existing == null -> {
                    val created = cur.createDirectory(seg)
                        ?: throw StorageException("could not create folder '$seg' for $rel")
                    if (created.name != seg) {
                        created.delete()
                        throw StorageException("provider named folder '${created.name}' instead of '$seg'")
                    }
                    created
                }
                existing.isDirectory -> existing
                else -> throw StorageException("path conflict: '$seg' in $rel is a file, not a folder")
            }
        }
        return cur
    }

    private fun createExact(parent: DocumentFile, name: String): DocumentFile {
        if (parent.findFile(name) != null) throw StorageException("'$name' already exists")
        val doc = parent.createFile(OCTET_STREAM, name)
            ?: throw StorageException("could not create '$name'")
        if (doc.name != name) {
            doc.delete()
            throw StorageException("provider named file '${doc.name}' instead of '$name'")
        }
        return doc
    }

    /** Renames to exactly [newName]; a provider-altered name is rolled back and counts as failure. */
    private fun renameExact(doc: DocumentFile, newName: String): Boolean {
        val oldName = doc.name
        val renamed = try {
            doc.renameTo(newName)
        } catch (e: Exception) {
            false
        }
        if (!renamed) return false
        if (doc.name == newName) return true
        if (oldName != null) {
            try {
                doc.renameTo(oldName)
            } catch (e: Exception) {
            }
        }
        return false
    }

    /** Restores a save left aside as `<name>.slot2sync-bak` by an interrupted write. */
    private fun recoverInterrupted(parent: DocumentFile, name: String) {
        val bak = parent.findFile(name + BAK_SUFFIX) ?: return
        if (parent.findFile(name) == null) {
            if (!renameExact(bak, name)) {
                throw StorageException("could not restore '$name' from ${name + BAK_SUFFIX}")
            }
        } else {
            // The new content was already renamed into place; the backup is stale.
            bak.delete()
        }
    }

    private fun writeNew(doc: DocumentFile, bytes: ByteArray) {
        ctx.contentResolver.openOutputStream(doc.uri, "w")?.use { it.write(bytes) }
            ?: throw StorageException("could not open '${doc.name}' for writing")
        if (doc.length() != bytes.size.toLong()) {
            throw StorageException("short write to '${doc.name}'")
        }
    }

    // SAF has no atomic replace: the content goes to a temp sibling, the old file
    // is renamed aside, the temp takes its name, and only then is the old one
    // deleted. Any failure leaves either the original or a restorable backup.
    private fun writeAtomic(root: DocumentFile, rel: String, bytes: ByteArray) {
        val segs = segments(rel)
        if (segs.isEmpty()) throw StorageException("empty path")
        val parent = ensureDirs(root, segs.dropLast(1), rel)
        val name = segs.last()
        recoverInterrupted(parent, name)

        val existing = parent.findFile(name)
        if (existing != null && !existing.isFile) {
            throw StorageException("path conflict: $rel is a folder, not a file")
        }

        val tmpName = name + TMP_SUFFIX
        parent.findFile(tmpName)?.delete()
        val tmp = createExact(parent, tmpName)
        try {
            writeNew(tmp, bytes)
        } catch (e: Exception) {
            tmp.delete()
            throw e
        }

        if (existing == null) {
            if (!renameExact(tmp, name)) {
                tmp.delete()
                throw StorageException("provider does not support renaming; cannot write $rel safely")
            }
            return
        }

        val bakName = name + BAK_SUFFIX
        if (!renameExact(existing, bakName)) {
            tmp.delete()
            throw StorageException("provider does not support renaming; cannot replace $rel safely")
        }
        if (!renameExact(tmp, name)) {
            tmp.delete()
            if (!renameExact(existing, name)) {
                throw StorageException("write of $rel interrupted; original kept as $bakName")
            }
            throw StorageException("could not move new content into $rel")
        }
        existing.delete()
    }

    private fun walk(dir: DocumentFile, prefix: String, out: JSArray) {
        val children = dir.listFiles()
        val names = children.mapNotNull { it.name }.toSet()
        for (child in children) {
            val name = child.name ?: continue
            if (name.endsWith(BAK_SUFFIX) && name.removeSuffix(BAK_SUFFIX) !in names) {
                // A failed restore keeps the backup in place; the next write retries it.
                try {
                    recoverInterrupted(dir, name.removeSuffix(BAK_SUFFIX))
                } catch (e: StorageException) {
                }
            }
        }
        for (child in dir.listFiles()) {
            val name = child.name ?: continue
            if (isInternal(name)) continue
            val rel = if (prefix.isEmpty()) name else "$prefix/$name"
            if (child.isDirectory) {
                walk(child, rel, out)
            } else {
                val e = JSObject()
                e.put("rel", rel)
                e.put("mtimeMs", child.lastModified())
                e.put("size", child.length())
                out.put(e)
            }
        }
    }

    @Command
    fun listFiles(invoke: Invoke) = runIo(invoke) {
        val a = invoke.parseArgs(ListArgs::class.java)
        val baseDir = resolve(openTree(a.tree, write = false), a.base)
        val entries = JSArray()
        if (baseDir != null && baseDir.isDirectory) {
            walk(baseDir, "", entries)
        }
        JSObject().put("entries", entries)
    }

    @Command
    fun stat(invoke: Invoke) = runIo(invoke) {
        val a = invoke.parseArgs(DocArgs::class.java)
        val doc = resolve(openTree(a.tree, write = false), a.rel)
            ?: throw StorageException("not found: ${a.rel}")
        JSObject().put("mtimeMs", doc.lastModified())
    }

    @Command
    fun exists(invoke: Invoke) = runIo(invoke) {
        val a = invoke.parseArgs(DocArgs::class.java)
        val found = try {
            resolve(openTree(a.tree, write = false), a.rel)?.exists() == true
        } catch (e: StorageException) {
            false
        }
        JSObject().put("exists", found)
    }

    @Command
    fun read(invoke: Invoke) = runIo(invoke) {
        val a = invoke.parseArgs(DocArgs::class.java)
        val doc = resolveFile(openTree(a.tree, write = false), a.rel)
        val bytes = ctx.contentResolver.openInputStream(doc.uri)?.use { it.readBytes() }
            ?: throw StorageException("could not open ${a.rel}")
        JSObject().put("dataBase64", Base64.encodeToString(bytes, Base64.NO_WRAP))
    }

    // `mtimeMs` is ignored: SAF cannot set lastModified. The engine records the
    // on-disk/virtual mtime pair after each download instead (mtime_overrides).
    @Command
    fun write(invoke: Invoke) = runIo(invoke) {
        val a = invoke.parseArgs(WriteArgs::class.java)
        val bytes = Base64.decode(a.dataBase64, Base64.DEFAULT)
        writeAtomic(openTree(a.tree, write = true), a.rel, bytes)
        JSObject()
    }

    @Command
    fun copy(invoke: Invoke) = runIo(invoke) {
        val a = invoke.parseArgs(CopyArgs::class.java)
        val src = resolveFile(openTree(a.srcTree, write = false), a.srcRel)
        val bytes = ctx.contentResolver.openInputStream(src.uri)?.use { it.readBytes() }
            ?: throw StorageException("could not open ${a.srcRel}")
        writeAtomic(openTree(a.destTree, write = true), a.destRel, bytes)
        JSObject()
    }

    /** Opens the SAF folder picker and persists the grant; resolves with `{ tree }`. */
    @Command
    fun pickFolder(invoke: Invoke) {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).addFlags(
            GRANT_FLAGS or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
        )
        startActivityForResult(invoke, intent, "onFolderPicked")
    }

    @ActivityCallback
    fun onFolderPicked(invoke: Invoke, result: ActivityResult) {
        val data = result.data
        val uri = data?.data
        if (result.resultCode != Activity.RESULT_OK || data == null || uri == null) {
            return invoke.reject("folder selection cancelled")
        }
        val flags = data.flags and GRANT_FLAGS
        if (flags != GRANT_FLAGS) {
            return invoke.reject("folder was not granted read and write access")
        }
        try {
            ctx.contentResolver.takePersistableUriPermission(uri, flags)
        } catch (e: SecurityException) {
            return invoke.reject("could not persist folder permission: ${e.message}")
        }
        invoke.resolve(JSObject().put("tree", uri.toString()))
    }
}
