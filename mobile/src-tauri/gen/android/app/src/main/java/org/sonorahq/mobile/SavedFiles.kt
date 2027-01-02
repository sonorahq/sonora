package org.sonorahq.mobile

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.webkit.MimeTypeMap
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException

private const val TREE = "savingTree"
/** The file that is being written. It is still noted after the app was stopped in the middle of it. */
private const val UNFINISHED = "savingFile"
/** How much is copied at a time. */
private const val PIECE = 1 shl 20

/** The folder the listener chose for saved songs, and the files in it. All but `chosen` may take long. */
class SavedFiles(private val context: Context) {
  private val kept = context.getSharedPreferences("phone", Context.MODE_PRIVATE)
  private val resolver = context.contentResolver

  /** The folder, unless none was chosen or the system took the right to write there back. */
  fun chosen(): Uri? {
    val tree = kept.getString(TREE, null)?.let(Uri::parse) ?: return null
    val held = resolver.persistedUriPermissions.any { it.uri == tree && it.isWritePermission }
    return tree.takeIf { held }
  }

  /** Keeps the folder across launches. */
  fun choose(tree: Uri) {
    val rights = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
    resolver.takePersistableUriPermission(tree, rights)
    kept.edit().putString(TREE, tree.toString()).apply()
  }

  /** What the listener knows a folder by: its path, as far as the system tells. */
  fun nameOf(tree: Uri): String {
    val path = DocumentsContract.getTreeDocumentId(tree).substringAfter(':', "")
    if (path.isNotEmpty() && tree.authority == "com.android.externalstorage.documents") return path
    return try {
      resolver.query(rootOf(tree), arrayOf(Document.COLUMN_DISPLAY_NAME), null, null, null)
        ?.use { if (it.moveToFirst()) it.getString(0) else null }
    } catch (error: Exception) {
      null
    } ?: path
  }

  /** The names of the files in `folder`, of which there are none before it is made. */
  fun names(tree: Uri, folder: String?): List<String> {
    dropUnfinished()
    val parent = when (folder) {
      null -> rootOf(tree)
      else -> child(tree, rootOf(tree), folder) ?: return emptyList()
    }
    return children(tree, parent).map { it.second }
  }

  /** Copies the file at `path` into `folder`, which is made when it is missing. */
  fun save(tree: Uri, folder: String?, name: String, path: String) {
    val root = rootOf(tree)
    val parent = when (folder) {
      null -> root
      else -> child(tree, root, folder)
        ?: DocumentsContract.createDocument(resolver, root, Document.MIME_TYPE_DIR, folder)
        ?: throw IOException("the folder was not made")
    }
    // The type the system itself gives the extension, or it would add one of its own.
    val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.'))
    val file = DocumentsContract.createDocument(
      resolver, parent, type ?: "application/octet-stream", name,
    ) ?: throw IOException("the file was not made")
    // Written at once, since the app may be stopped before the copy is through.
    kept.edit().putString(UNFINISHED, file.toString()).commit()
    try {
      val out = resolver.openOutputStream(file) ?: throw IOException("the file does not open")
      out.use { File(path).inputStream().use { from -> from.copyTo(it, PIECE) } }
      kept.edit().remove(UNFINISHED).commit()
    } catch (error: Exception) {
      dropUnfinished()
      throw error
    }
  }

  /** Deletes a file whose copy broke off. Half a song would pass for a whole one the next time. */
  private fun dropUnfinished() {
    val file = kept.getString(UNFINISHED, null)?.let(Uri::parse) ?: return
    try {
      DocumentsContract.deleteDocument(resolver, file)
    } catch (_: Exception) {
      // It is gone already, or its folder is out of reach.
    }
    kept.edit().remove(UNFINISHED).commit()
  }

  private fun rootOf(tree: Uri): Uri = DocumentsContract.buildDocumentUriUsingTree(
    tree, DocumentsContract.getTreeDocumentId(tree),
  )

  private fun child(tree: Uri, parent: Uri, name: String): Uri? =
    children(tree, parent).find { it.second == name }?.first

  private fun children(tree: Uri, parent: Uri): List<Pair<Uri, String>> {
    val inside = DocumentsContract.buildChildDocumentsUriUsingTree(
      tree, DocumentsContract.getDocumentId(parent),
    )
    val columns = arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME)
    val rows = resolver.query(inside, columns, null, null, null)
      ?: throw FileNotFoundException("the folder does not answer")
    return rows.use {
      buildList {
        while (it.moveToNext()) {
          val uri = DocumentsContract.buildDocumentUriUsingTree(tree, it.getString(0))
          add(uri to (it.getString(1) ?: ""))
        }
      }
    }
  }
}
