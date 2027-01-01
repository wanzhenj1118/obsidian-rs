import Foundation
import QuickLookUI
import UniformTypeIdentifiers

@objc(PreviewProvider)
final class PreviewProvider: QLPreviewProvider, QLPreviewingController {
    func providePreview(
        for request: QLFilePreviewRequest,
        completionHandler handler: @escaping (QLPreviewReply?, Error?) -> Void
    ) {
        let fileURL = request.fileURL
        let accessed = fileURL.startAccessingSecurityScopedResource()
        defer {
            if accessed {
                fileURL.stopAccessingSecurityScopedResource()
            }
        }

        let tmpPDF = FileManager.default.temporaryDirectory
            .appendingPathComponent("obsidian-rs-ql-\(UUID().uuidString).pdf")
        defer {
            try? FileManager.default.removeItem(at: tmpPDF)
        }

        var errBuf = [CChar](repeating: 0, count: 1024)
        let rc = fileURL.path.withCString { mdCStr in
            tmpPDF.path.withCString { pdfCStr in
                obsidian_rs_render_markdown_pdf(mdCStr, pdfCStr, 1, &errBuf, errBuf.count)
            }
        }

        guard rc == 0 else {
            let msg = String(cString: errBuf)
            let err = NSError(
                domain: "dev.obsidian-rs.app.quicklook",
                code: Int(rc),
                userInfo: [
                    NSLocalizedDescriptionKey: msg.isEmpty ? "Obsidian-RS PDF 渲染失败 (code \(rc))" : msg
                ]
            )
            handler(nil, err)
            return
        }

        do {
            let pdfData = try Data(contentsOf: tmpPDF)
            let reply = QLPreviewReply(
                dataOfContentType: .pdf,
                contentSize: CGSize(width: 800, height: 1040)
            ) { replyToUpdate in
                replyToUpdate.title = fileURL.lastPathComponent
                return pdfData
            }
            handler(reply, nil)
        } catch {
            handler(nil, error)
        }
    }
}
