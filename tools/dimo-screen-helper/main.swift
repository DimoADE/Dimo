import AppKit
import ApplicationServices
import CoreGraphics
import CoreMedia
import CoreVideo
import Foundation
import ScreenCaptureKit
import VideoToolbox

// MARK: - Protocol Models

struct ScreenSourceInfo: Codable {
    let id: String
    let kind: String // "display" | "window"
    let title: String
    let appName: String
    let width: Int
    let height: Int
    let x: Double
    let y: Double
}

struct SourcesResponse: Codable {
    let screenRecordingGranted: Bool
    let accessibilityGranted: Bool
    let displays: [ScreenSourceInfo]
    let windows: [ScreenSourceInfo]
}

struct InputCommand: Decodable {
    let type: String
    let x: Double?
    let y: Double?
    let dx: Double?
    let dy: Double?
    let dxPx: Double?
    let dyPx: Double?
    let button: String?
    let key: String?
    let modifiers: [String]?
    let text: String?
    let sourceKind: String?
    let sourceId: String?
    let maxWidth: Int?
    let fps: Int?
}

// MARK: - Binary Packet Writer (stdout)
// Header (24 bytes, big-endian):
//   [0..2]   "DS" magic
//   [2]      version = 1
//   [3]      codec = 1 (H.264 Annex-B)
//   [4]      flags (bit 0 = keyframe)
//   [5]      reserved = 0
//   [6..8]   width (u16)
//   [8..10]  height (u16)
//   [10..14] seq (u32)
//   [14..22] timestampMs (u64)
//   [22..26] payloadLength (u32) -> total header = 26 bytes

final class FramePacketWriter: @unchecked Sendable {
    private let lock = NSLock()
    private var seq: UInt32 = 0
    private let stdoutFD = FileHandle.standardOutput.fileDescriptor

    func writeH264Frame(
        annexB: Data,
        width: UInt16,
        height: UInt16,
        isKeyframe: Bool,
        timestampMs: UInt64
    ) {
        lock.lock()
        defer { lock.unlock() }
        seq &+= 1
        var header = Data(capacity: 26)
        header.append(0x44) // 'D'
        header.append(0x53) // 'S'
        header.append(1)    // version
        header.append(1)    // codec: H.264 Annex-B
        header.append(isKeyframe ? 1 : 0)
        header.append(0)    // reserved
        appendBE(&header, width)
        appendBE(&header, height)
        appendBE(&header, seq)
        appendBE(&header, timestampMs)
        appendBE(&header, UInt32(annexB.count))

        writeAll(header)
        writeAll(annexB)
    }

    func writeControlJSON(_ jsonData: Data) {
        lock.lock()
        defer { lock.unlock() }
        seq &+= 1
        var header = Data(capacity: 26)
        header.append(0x44) // 'D'
        header.append(0x53) // 'S'
        header.append(1)    // version
        header.append(2)    // codec: 2 = UTF-8 JSON control event
        header.append(0)    // flags
        header.append(0)    // reserved
        appendBE(&header, UInt16(0))
        appendBE(&header, UInt16(0))
        appendBE(&header, seq)
        appendBE(&header, UInt64(Date().timeIntervalSince1970 * 1000))
        appendBE(&header, UInt32(jsonData.count))

        writeAll(header)
        writeAll(jsonData)
    }

    private func appendBE<T: FixedWidthInteger>(_ data: inout Data, _ value: T) {
        var big = value.bigEndian
        withUnsafeBytes(of: &big) { data.append(contentsOf: $0) }
    }

    private func writeAll(_ data: Data) {
        data.withUnsafeBytes { rawBuf in
            guard let base = rawBuf.baseAddress else { return }
            var remaining = rawBuf.count
            var offset = 0
            while remaining > 0 {
                let written = Darwin.write(stdoutFD, base.advanced(by: offset), remaining)
                if written <= 0 {
                    if errno == EINTR { continue }
                    exit(0)
                }
                remaining -= written
                offset += written
            }
        }
    }
}

// MARK: - Hardware H.264 Encoder (VideoToolbox, Zero-B-Frame Low Latency)

final class H264Encoder: @unchecked Sendable {
    private let lock = NSLock()
    private var session: VTCompressionSession?
    private var currentWidth: Int32 = 0
    private var currentHeight: Int32 = 0
    private var forceNextKeyframe = true
    private let fps: Int
    private let bitrate: Int
    private let writer: FramePacketWriter

    init(fps: Int, bitrate: Int, writer: FramePacketWriter) {
        self.fps = max(15, min(120, fps))
        self.bitrate = max(500_000, min(30_000_000, bitrate))
        self.writer = writer
    }

    func requestKeyframe() {
        lock.lock()
        forceNextKeyframe = true
        lock.unlock()
    }

    func encode(pixelBuffer: CVPixelBuffer, pts: CMTime) {
        let width = Int32(CVPixelBufferGetWidth(pixelBuffer))
        let height = Int32(CVPixelBufferGetHeight(pixelBuffer))
        guard width > 0, height > 0 else { return }

        lock.lock()
        if session == nil || currentWidth != width || currentHeight != height {
            rebuildSession(width: width, height: height)
        }
        guard let activeSession = session else {
            lock.unlock()
            return
        }
        let shouldForceKey = forceNextKeyframe
        forceNextKeyframe = false
        lock.unlock()

        var frameProps: CFDictionary?
        if shouldForceKey {
            frameProps = [kVTEncodeFrameOptionKey_ForceKeyFrame: kCFBooleanTrue!] as CFDictionary
        }
        let encodeStatus = VTCompressionSessionEncodeFrame(
            activeSession,
            imageBuffer: pixelBuffer,
            presentationTimeStamp: pts,
            duration: CMTime(value: 1, timescale: CMTimeScale(fps)),
            frameProperties: frameProps,
            sourceFrameRefcon: nil,
            infoFlagsOut: nil
        )
        if encodeStatus != noErr {
            fputs("VTCompressionSessionEncodeFrame error: \(encodeStatus)\n", stderr)
        }
    }

    private func rebuildSession(width: Int32, height: Int32) {
        if let old = session {
            VTCompressionSessionInvalidate(old)
            session = nil
        }
        currentWidth = width
        currentHeight = height
        forceNextKeyframe = true

        var created: VTCompressionSession?
        let encoderSpec: [CFString: Any] = [
            kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder: true,
        ]
        let status = VTCompressionSessionCreate(
            allocator: kCFAllocatorDefault,
            width: width,
            height: height,
            codecType: kCMVideoCodecType_H264,
            encoderSpecification: encoderSpec as CFDictionary,
            imageBufferAttributes: nil,
            compressedDataAllocator: nil,
            outputCallback: h264OutputCallback,
            refcon: Unmanaged.passUnretained(self).toOpaque(),
            compressionSessionOut: &created
        )
        guard status == noErr, let s = created else {
            fputs("VTCompressionSessionCreate failed: \(status)\n", stderr)
            return
        }
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, value: kCFBooleanTrue)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_MaximizePowerEfficiency, value: kCFBooleanFalse)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_MoreFramesBeforeStart, value: kCFBooleanFalse)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_MoreFramesAfterEnd, value: kCFBooleanFalse)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_ProfileLevel, value: kVTProfileLevel_H264_High_AutoLevel)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_ExpectedFrameRate, value: NSNumber(value: fps))
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_MaxKeyFrameInterval, value: NSNumber(value: fps * 3))
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, value: NSNumber(value: 3.0))
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_AverageBitRate, value: NSNumber(value: bitrate))
        let bytesPerSec = max(100_000, bitrate / 8)
        let rateLimits: [NSNumber] = [NSNumber(value: Int(Double(bytesPerSec) * 1.5)), NSNumber(value: 1)]
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_DataRateLimits, value: rateLimits as CFArray)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_MaxFrameDelayCount, value: NSNumber(value: 0))
        VTCompressionSessionPrepareToEncodeFrames(s)
        session = s
    }

    fileprivate func handleEncodedSample(_ sampleBuffer: CMSampleBuffer) {
        guard CMSampleBufferDataIsReady(sampleBuffer),
              let dataBuffer = CMSampleBufferGetDataBuffer(sampleBuffer)
        else { return }

        var isKeyframe = true
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false) as? [[CFString: Any]],
           let first = attachments.first,
           let notSync = first[kCMSampleAttachmentKey_NotSync] as? Bool
        {
            isKeyframe = !notSync
        }

        var annexB = Data()
        let startCode: [UInt8] = [0x00, 0x00, 0x00, 0x01]

        if isKeyframe, let formatDesc = CMSampleBufferGetFormatDescription(sampleBuffer) {
            var spsPtr: UnsafePointer<UInt8>?
            var spsSize = 0
            var ppsPtr: UnsafePointer<UInt8>?
            var ppsSize = 0
            if CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                formatDesc, parameterSetIndex: 0,
                parameterSetPointerOut: &spsPtr, parameterSetSizeOut: &spsSize,
                parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil
            ) == noErr, let spsPtr {
                annexB.append(contentsOf: startCode)
                annexB.append(spsPtr, count: spsSize)
            }
            if CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                formatDesc, parameterSetIndex: 1,
                parameterSetPointerOut: &ppsPtr, parameterSetSizeOut: &ppsSize,
                parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil
            ) == noErr, let ppsPtr {
                annexB.append(contentsOf: startCode)
                annexB.append(ppsPtr, count: ppsSize)
            }
        }

        var totalLen = 0
        var dataPointer: UnsafeMutablePointer<Int8>?
        guard CMBlockBufferGetDataPointer(
            dataBuffer, atOffset: 0, lengthAtOffsetOut: nil,
            totalLengthOut: &totalLen, dataPointerOut: &dataPointer
        ) == noErr, let basePtr = dataPointer else { return }

        var offset = 0
        while offset + 4 <= totalLen {
            var naluLenBE: UInt32 = 0
            memcpy(&naluLenBE, basePtr.advanced(by: offset), 4)
            let naluLen = Int(UInt32(bigEndian: naluLenBE))
            offset += 4
            guard naluLen > 0, offset + naluLen <= totalLen else { break }
            annexB.append(contentsOf: startCode)
            basePtr.advanced(by: offset).withMemoryRebound(to: UInt8.self, capacity: naluLen) { ptr in
                annexB.append(ptr, count: naluLen)
            }
            offset += naluLen
        }

        guard !annexB.isEmpty else { return }
        let tsMs = UInt64(Date().timeIntervalSince1970 * 1000)
        writer.writeH264Frame(
            annexB: annexB,
            width: UInt16(clamping: currentWidth),
            height: UInt16(clamping: currentHeight),
            isKeyframe: isKeyframe,
            timestampMs: tsMs
        )
    }

    func stop() {
        lock.lock()
        if let s = session {
            VTCompressionSessionInvalidate(s)
            session = nil
        }
        lock.unlock()
    }
}

private let h264OutputCallback: VTCompressionOutputCallback = { refcon, _, status, _, sampleBuffer in
    guard status == noErr, let refcon, let sampleBuffer else { return }
    let encoder = Unmanaged<H264Encoder>.fromOpaque(refcon).takeUnretainedValue()
    encoder.handleEncodedSample(sampleBuffer)
}

// MARK: - Context-Aware Cursor Probe (macOS Accessibility, Debounced 120ms)

struct CursorContextEvent: Encodable {
    let type = "cursorContext"
    let kind: String // "textInput" | "file" | "button" | "titleBar" | "none"
    let label: String
    let isPassword: Bool
}

final class CursorContextProbe: @unchecked Sendable {
    private let writer: FramePacketWriter
    private let queue = DispatchQueue(label: "dimo.screen.contextProbe", qos: .utility)
    private var pendingWork: DispatchWorkItem?
    private var lastSignature: String = ""

    init(writer: FramePacketWriter) {
        self.writer = writer
    }

    func schedule(at point: CGPoint, delayMs: Int = 120) {
        queue.async { [weak self] in
            guard let self else { return }
            self.pendingWork?.cancel()
            let work = DispatchWorkItem { [weak self] in
                self?.inspect(at: point)
            }
            self.pendingWork = work
            self.queue.asyncAfter(deadline: .now() + .milliseconds(delayMs), execute: work)
        }
    }

    private func copyStringAttr(_ elem: AXUIElement, _ attr: String) -> String? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(elem, attr as CFString, &value) == .success,
              let str = value as? String
        else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private func hasAttr(_ elem: AXUIElement, _ attr: String) -> Bool {
        var value: CFTypeRef?
        return AXUIElementCopyAttributeValue(elem, attr as CFString, &value) == .success && value != nil
    }

    private func copyBoolAttr(_ elem: AXUIElement, _ attr: String) -> Bool {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(elem, attr as CFString, &value) == .success else { return false }
        if let b = value as? Bool { return b }
        if let n = value as? NSNumber { return n.boolValue }
        return false
    }

    private func copyParent(_ elem: AXUIElement) -> AXUIElement? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(elem, kAXParentAttribute as CFString, &value) == .success,
              let val = value,
              CFGetTypeID(val) == AXUIElementGetTypeID()
        else { return nil }
        return (val as! AXUIElement)
    }

    private func isIBeamCursor() -> Bool {
        guard let sysImg = NSCursor.currentSystem?.image.tiffRepresentation,
              let ibeamImg = NSCursor.iBeam.image.tiffRepresentation
        else { return false }
        return sysImg == ibeamImg
    }

    private func classifyElement(_ elem: AXUIElement) -> (kind: String, label: String, isPassword: Bool)? {
        let role = copyStringAttr(elem, kAXRoleAttribute) ?? ""
        let subrole = copyStringAttr(elem, kAXSubroleAttribute) ?? ""
        let roleDesc = (copyStringAttr(elem, kAXRoleDescriptionAttribute) ?? "").lowercased()
        let rawTitle = copyStringAttr(elem, kAXTitleAttribute)
            ?? copyStringAttr(elem, kAXDescriptionAttribute)
            ?? copyStringAttr(elem, kAXPlaceholderValueAttribute)
            ?? ""
        let shortLabel = rawTitle.count > 16 ? String(rawTitle.prefix(16)) + "…" : rawTitle

        // 1. Text / Password / Rich-Text / Web ContentEditable Input
        if role == kAXTextFieldRole
            || role == kAXTextAreaRole
            || role == kAXComboBoxRole
            || subrole == kAXSearchFieldSubrole
            || subrole == kAXSecureTextFieldSubrole
            || copyBoolAttr(elem, "AXEditable")
            || roleDesc.contains("text field")
            || roleDesc.contains("text area")
            || roleDesc.contains("search")
            || roleDesc.contains("文本")
            || roleDesc.contains("输入")
            || roleDesc.contains("搜索")
        {
            let isPwd = (subrole == kAXSecureTextFieldSubrole)
            return ("textInput", isPwd ? "密码输入" : (shortLabel.isEmpty ? "输入框" : shortLabel), isPwd)
        }

        // 2. File / Row / Cell / Tab / Finder Item
        if role == kAXRowRole
            || role == kAXCellRole
            || role == "AXOutlineRow"
            || role == "AXTab"
            || hasAttr(elem, kAXFilenameAttribute)
            || hasAttr(elem, kAXURLAttribute)
        {
            return ("file", shortLabel.isEmpty ? "项目" : shortLabel, false)
        }

        // 3. Button / Link / Checkbox / Popup / Menu Item
        if role == kAXButtonRole
            || role == "AXLink"
            || role == kAXCheckBoxRole
            || role == kAXRadioButtonRole
            || role == kAXPopUpButtonRole
            || role == kAXMenuItemRole
        {
            return ("button", shortLabel, false)
        }

        // 4. Window Title Bar / Toolbar
        if role == kAXToolbarRole || subrole == kAXStandardWindowSubrole {
            return ("titleBar", shortLabel, false)
        }

        // 5. Read-only Selectable Text (articles, messages, code blocks, logs)
        if role == kAXStaticTextRole {
            return ("textSelect", shortLabel, false)
        }

        return nil
    }

    private func inspect(at point: CGPoint) {
        guard AXIsProcessTrusted() else { return }
        let systemWide = AXUIElementCreateSystemWide()
        var hitRef: AXUIElement?
        var leafTextMatch: (kind: String, label: String, isPassword: Bool)?
        if AXUIElementCopyElementAtPosition(systemWide, Float(point.x), Float(point.y), &hitRef) == .success,
           let startElem = hitRef
        {
            // Walk up to 5 ancestor levels so an editable AXTextArea/AXTextField ancestor
            // takes precedence over an inner AXStaticText leaf node.
            var current: AXUIElement? = startElem
            var depth = 0
            while let elem = current, depth < 5 {
                if let match = classifyElement(elem) {
                    if match.kind == "textSelect" {
                        if leafTextMatch == nil { leafTextMatch = match }
                    } else {
                        emitIfChanged(kind: match.kind, label: match.label, isPassword: match.isPassword)
                        return
                    }
                }
                current = copyParent(elem)
                depth += 1
            }
        }

        // Fallback 1: Check currently focused UI element (e.g. after clicking into a web/Electron input)
        var focusedRef: CFTypeRef?
        if AXUIElementCopyAttributeValue(systemWide, kAXFocusedUIElementAttribute as CFString, &focusedRef) == .success,
           let val = focusedRef,
           CFGetTypeID(val) == AXUIElementGetTypeID()
        {
            let focusedElem = val as! AXUIElement
            if let match = classifyElement(focusedElem), match.kind == "textInput" {
                if isIBeamCursor() {
                    emitIfChanged(kind: match.kind, label: match.label, isPassword: match.isPassword)
                    return
                }
            }
        }

        // Fallback 2: If hit was read-only text or cursor is I-beam over non-editable content -> textSelect
        if let textMatch = leafTextMatch {
            emitIfChanged(kind: textMatch.kind, label: textMatch.label, isPassword: false)
            return
        }
        if isIBeamCursor() {
            emitIfChanged(kind: "textSelect", label: "文本", isPassword: false)
            return
        }

        emitIfChanged(kind: "none", label: "", isPassword: false)
    }

    private func emitIfChanged(kind: String, label: String, isPassword: Bool) {
        let sig = "\(kind)|\(label)|\(isPassword)"
        guard sig != lastSignature else { return }
        lastSignature = sig
        let evt = CursorContextEvent(kind: kind, label: label, isPassword: isPassword)
        if let data = try? JSONEncoder().encode(evt) {
            writer.writeControlJSON(data)
        }
    }
}

// MARK: - Native Input Injector (CGEvent)

final class InputInjector: @unchecked Sendable {
    private let lock = NSLock()
    private var targetBounds: CGRect = CGDisplayBounds(CGMainDisplayID())
    private var isLeftButtonDown = false
    private let contextProbe: CursorContextProbe?

    init(contextProbe: CursorContextProbe? = nil) {
        self.contextProbe = contextProbe
    }

    func updateBounds(_ rect: CGRect) {
        lock.lock()
        targetBounds = rect
        lock.unlock()
    }

    private func liveCursorPoint() -> CGPoint {
        if let loc = CGEvent(source: nil)?.location {
            return loc
        }
        return CGPoint(x: targetBounds.midX, y: targetBounds.midY)
    }

    private func resolvePoint(
        normX: Double?,
        normY: Double?,
        dx: Double?,
        dy: Double?,
        dxPx: Double?,
        dyPx: Double?
    ) -> (point: CGPoint, deltaX: Int64, deltaY: Int64) {
        lock.lock()
        let bounds = targetBounds
        lock.unlock()

        let current = liveCursorPoint()
        if let nx = normX, let ny = normY {
            let clampedX = max(0.0, min(1.0, nx))
            let clampedY = max(0.0, min(1.0, ny))
            let pt = CGPoint(
                x: bounds.origin.x + clampedX * bounds.size.width,
                y: bounds.origin.y + clampedY * bounds.size.height
            )
            return (pt, Int64((pt.x - current.x).rounded()), Int64((pt.y - current.y).rounded()))
        }
        if let px = dxPx, let py = dyPx {
            let nextX = max(bounds.minX, min(bounds.maxX - 1, current.x + px))
            let nextY = max(bounds.minY, min(bounds.maxY - 1, current.y + py))
            return (CGPoint(x: nextX, y: nextY), Int64(px.rounded()), Int64(py.rounded()))
        }
        if let dX = dx, let dY = dy {
            let px = dX * bounds.size.width
            let py = dY * bounds.size.height
            let nextX = max(bounds.minX, min(bounds.maxX - 1, current.x + px))
            let nextY = max(bounds.minY, min(bounds.maxY - 1, current.y + py))
            return (CGPoint(x: nextX, y: nextY), Int64(px.rounded()), Int64(py.rounded()))
        }
        return (current, 0, 0)
    }

    func handle(_ cmd: InputCommand) {
        switch cmd.type {
        case "move", "dragMove":
            let resolved = resolvePoint(
                normX: cmd.x, normY: cmd.y,
                dx: cmd.dx, dy: cmd.dy,
                dxPx: cmd.dxPx, dyPx: cmd.dyPx
            )
            lock.lock()
            let dragging = isLeftButtonDown || cmd.type == "dragMove"
            lock.unlock()
            let eventType: CGEventType = dragging ? .leftMouseDragged : .mouseMoved
            if let ev = CGEvent(mouseEventSource: nil, mouseType: eventType, mouseCursorPosition: resolved.point, mouseButton: .left) {
                ev.setIntegerValueField(.mouseEventDeltaX, value: resolved.deltaX)
                ev.setIntegerValueField(.mouseEventDeltaY, value: resolved.deltaY)
                ev.post(tap: .cghidEventTap)
            }
            if !dragging {
                contextProbe?.schedule(at: resolved.point, delayMs: 120)
            }

        case "click":
            let resolved = resolvePoint(normX: cmd.x, normY: cmd.y, dx: nil, dy: nil, dxPx: nil, dyPx: nil)
            let isRight = cmd.button == "right"
            let downType: CGEventType = isRight ? .rightMouseDown : .leftMouseDown
            let upType: CGEventType = isRight ? .rightMouseUp : .leftMouseUp
            let btn: CGMouseButton = isRight ? .right : .left
            CGEvent(mouseEventSource: nil, mouseType: downType, mouseCursorPosition: resolved.point, mouseButton: btn)?.post(tap: .cghidEventTap)
            CGEvent(mouseEventSource: nil, mouseType: upType, mouseCursorPosition: resolved.point, mouseButton: btn)?.post(tap: .cghidEventTap)
            contextProbe?.schedule(at: resolved.point, delayMs: 70)

        case "doubleClick":
            let resolved = resolvePoint(normX: cmd.x, normY: cmd.y, dx: nil, dy: nil, dxPx: nil, dyPx: nil)
            for clickCount in Int64(1)...2 {
                if let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: resolved.point, mouseButton: .left) {
                    down.setIntegerValueField(.mouseEventClickState, value: clickCount)
                    down.post(tap: .cghidEventTap)
                }
                if let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: resolved.point, mouseButton: .left) {
                    up.setIntegerValueField(.mouseEventClickState, value: clickCount)
                    up.post(tap: .cghidEventTap)
                }
            }

        case "rightClick":
            let resolved = resolvePoint(normX: cmd.x, normY: cmd.y, dx: nil, dy: nil, dxPx: nil, dyPx: nil)
            CGEvent(mouseEventSource: nil, mouseType: .rightMouseDown, mouseCursorPosition: resolved.point, mouseButton: .right)?.post(tap: .cghidEventTap)
            CGEvent(mouseEventSource: nil, mouseType: .rightMouseUp, mouseCursorPosition: resolved.point, mouseButton: .right)?.post(tap: .cghidEventTap)

        case "mouseDown", "dragStart":
            let resolved = resolvePoint(normX: cmd.x, normY: cmd.y, dx: nil, dy: nil, dxPx: nil, dyPx: nil)
            let isRight = cmd.button == "right"
            if !isRight {
                lock.lock()
                isLeftButtonDown = true
                lock.unlock()
            }
            let downType: CGEventType = isRight ? .rightMouseDown : .leftMouseDown
            let btn: CGMouseButton = isRight ? .right : .left
            CGEvent(mouseEventSource: nil, mouseType: downType, mouseCursorPosition: resolved.point, mouseButton: btn)?.post(tap: .cghidEventTap)

        case "mouseUp", "dragEnd":
            let resolved = resolvePoint(normX: cmd.x, normY: cmd.y, dx: nil, dy: nil, dxPx: nil, dyPx: nil)
            let isRight = cmd.button == "right"
            if !isRight {
                lock.lock()
                isLeftButtonDown = false
                lock.unlock()
            }
            let upType: CGEventType = isRight ? .rightMouseUp : .leftMouseUp
            let btn: CGMouseButton = isRight ? .right : .left
            CGEvent(mouseEventSource: nil, mouseType: upType, mouseCursorPosition: resolved.point, mouseButton: btn)?.post(tap: .cghidEventTap)

        case "scroll":
            let dy = Int32((cmd.dy ?? 0).rounded())
            let dx = Int32((cmd.dx ?? 0).rounded())
            if let ev = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 2, wheel1: dy, wheel2: dx, wheel3: 0) {
                ev.post(tap: .cghidEventTap)
            }

        case "key":
            guard let keyName = cmd.key else { return }
            let flags = parseModifierFlags(cmd.modifiers ?? [])
            if let keyCode = keyCodeForName(keyName) {
                if let down = CGEvent(keyboardEventSource: nil, virtualKey: keyCode, keyDown: true) {
                    down.flags = flags
                    down.post(tap: .cghidEventTap)
                }
                if let up = CGEvent(keyboardEventSource: nil, virtualKey: keyCode, keyDown: false) {
                    up.flags = flags
                    up.post(tap: .cghidEventTap)
                }
            }

        case "text":
            guard let text = cmd.text, !text.isEmpty else { return }
            let utf16 = Array(text.utf16)
            if let down = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: true) {
                down.keyboardSetUnicodeString(stringLength: utf16.count, unicodeString: utf16)
                down.post(tap: .cghidEventTap)
            }
            if let up = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: false) {
                up.keyboardSetUnicodeString(stringLength: utf16.count, unicodeString: utf16)
                up.post(tap: .cghidEventTap)
            }

        default:
            break
        }
    }

    private func parseModifierFlags(_ modifiers: [String]) -> CGEventFlags {
        var flags: CGEventFlags = []
        for mod in modifiers {
            switch mod.lowercased() {
            case "cmd", "command", "meta", "win", "super": flags.insert(.maskCommand)
            case "ctrl", "control": flags.insert(.maskControl)
            case "alt", "option": flags.insert(.maskAlternate)
            case "shift": flags.insert(.maskShift)
            default: break
            }
        }
        return flags
    }

    private func keyCodeForName(_ name: String) -> CGKeyCode? {
        switch name.lowercased() {
        // Control & navigation keys
        case "enter", "return": return 36
        case "tab": return 48
        case "space", " ": return 49
        case "backspace", "delete": return 51
        case "forwarddelete", "del": return 117
        case "escape", "esc": return 53
        case "capslock": return 57
        case "home": return 115
        case "end": return 119
        case "pageup", "pgup": return 116
        case "pagedown", "pgdn": return 121
        case "left", "arrowleft": return 123
        case "right", "arrowright": return 124
        case "down", "arrowdown": return 125
        case "up", "arrowup": return 126
        // Function keys F1-F12
        case "f1": return 122
        case "f2": return 120
        case "f3": return 99
        case "f4": return 118
        case "f5": return 96
        case "f6": return 97
        case "f7": return 98
        case "f8": return 100
        case "f9": return 101
        case "f10": return 109
        case "f11": return 103
        case "f12": return 111
        // Letters A-Z (US ANSI virtual keycodes)
        case "a": return 0
        case "s": return 1
        case "d": return 2
        case "f": return 3
        case "h": return 4
        case "g": return 5
        case "z": return 6
        case "x": return 7
        case "c": return 8
        case "v": return 9
        case "b": return 11
        case "q": return 12
        case "w": return 13
        case "e": return 14
        case "r": return 15
        case "y": return 16
        case "t": return 17
        case "o": return 31
        case "u": return 32
        case "i": return 34
        case "p": return 35
        case "l": return 37
        case "j": return 38
        case "k": return 40
        case "n": return 45
        case "m": return 46
        // Digits 0-9
        case "1": return 18
        case "2": return 19
        case "3": return 20
        case "4": return 21
        case "5": return 23
        case "6": return 22
        case "7": return 26
        case "8": return 28
        case "9": return 25
        case "0": return 29
        // Punctuation & symbols
        case "-", "minus": return 27
        case "=", "equal": return 24
        case "[", "bracketleft": return 33
        case "]", "bracketright": return 30
        case "\\", "backslash": return 42
        case ";", "semicolon": return 41
        case "'", "quote": return 39
        case ",", "comma": return 43
        case ".", "period": return 47
        case "/", "slash": return 44
        case "`", "backquote", "grave": return 50
        default: return nil
        }
    }
}

// MARK: - ScreenCaptureKit Stream Coordinator

final class ScreenCaptureCoordinator: NSObject, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
    private let encoder: H264Encoder
    private let injector: InputInjector
    private let outputQueue = DispatchQueue(label: "dev.dimo.screen-helper.capture", qos: .userInteractive)
    private var stream: SCStream?
    private var maxWidth: Int
    private var fps: Int

    init(encoder: H264Encoder, injector: InputInjector, maxWidth: Int, fps: Int) {
        self.encoder = encoder
        self.injector = injector
        self.maxWidth = max(320, min(3840, maxWidth))
        self.fps = max(15, min(120, fps))
    }

    func start(sourceKind: String, sourceId: String?) async throws {
        if let existing = stream {
            try? await existing.stopCapture()
            stream = nil
        }
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        let filter: SCContentFilter
        let sourceBounds: CGRect

        if sourceKind == "window",
           let rawID = sourceId,
           let winID = CGWindowID(rawID),
           let window = content.windows.first(where: { $0.windowID == winID })
        {
            filter = SCContentFilter(desktopIndependentWindow: window)
            sourceBounds = window.frame
        } else {
            let display: SCDisplay
            if let rawID = sourceId,
               let dispID = CGDirectDisplayID(rawID),
               let matched = content.displays.first(where: { $0.displayID == dispID })
            {
                display = matched
            } else if let first = content.displays.first {
                display = first
            } else {
                throw NSError(domain: "DimoScreenHelper", code: 1, userInfo: [NSLocalizedDescriptionKey: "No display available"])
            }
            filter = SCContentFilter(display: display, excludingWindows: [])
            sourceBounds = display.frame
        }

        injector.updateBounds(sourceBounds)

        let backingScale = Double(NSScreen.main?.backingScaleFactor ?? 2.0)
        let nativePixelW = sourceBounds.width * max(1.0, backingScale)
        let aspect = sourceBounds.height > 0 ? (sourceBounds.width / sourceBounds.height) : (16.0 / 9.0)
        var targetW = min(Int(nativePixelW.rounded()), maxWidth)
        targetW = max(320, targetW - (targetW % 2))
        var targetH = max(240, Int((Double(targetW) / aspect).rounded()))
        targetH = targetH - (targetH % 2)

        let config = SCStreamConfiguration()
        config.width = targetW
        config.height = targetH
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(fps))
        config.queueDepth = 3
        config.scalesToFit = true
        config.showsCursor = true
        config.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        if #available(macOS 14.0, *) {
            config.ignoreShadowsSingleWindow = true
        }

        let newStream = SCStream(filter: filter, configuration: config, delegate: self)
        try newStream.addStreamOutput(self, type: .screen, sampleHandlerQueue: outputQueue)
        encoder.requestKeyframe()
        try await newStream.startCapture()
        stream = newStream
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen,
              CMSampleBufferIsValid(sampleBuffer),
              let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer)
        else { return }
        let pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
        encoder.encode(pixelBuffer: pixelBuffer, pts: pts)
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        fputs("SCStream stopped: \(error.localizedDescription)\n", stderr)
    }
}

// MARK: - CLI Entry Point

func listSources() async {
    let screenGranted = CGPreflightScreenCaptureAccess()
    let accessGranted = AXIsProcessTrusted()
    var displays: [ScreenSourceInfo] = []
    var windows: [ScreenSourceInfo] = []

    let excludedBundleIDs: Set<String> = [
        "com.apple.dock",
        "com.apple.notificationcenterui",
        "com.apple.controlcenter",
        "com.apple.systemuiserver",
        "com.apple.WindowManager",
        "com.apple.wallpaper.agent",
        "com.apple.Spotlight",
        "com.apple.loginwindow",
        "com.apple.TextInputMenuAgent",
        "com.apple.TextInputSwitcher",
        "com.apple.ScreenContinuityShell",
        "com.apple.AccessibilityVisualsAgent",
        "com.apple.AutoFillPanel",
        "com.apple.universalcontrol",
        "com.apple.CoreLocationAgent",
        "com.apple.universalAccessAuthWarn",
    ]
    let excludedAppNames: Set<String> = [
        "Window Server",
        "Dock",
        "程序坞",
        "Control Center",
        "控制中心",
        "Notification Center",
        "通知中心",
        "WindowManager",
        "Wallpaper",
        "墙纸",
        "SystemUIServer",
        "Spotlight",
        "聚焦",
        "universalAccessAuthWarn",
    ]

    if screenGranted,
       let content = try? await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
    {
        for (idx, disp) in content.displays.enumerated() {
            displays.append(ScreenSourceInfo(
                id: String(disp.displayID),
                kind: "display",
                title: idx == 0 ? "主显示器" : "显示器 \(idx + 1)",
                appName: "Display",
                width: disp.width,
                height: disp.height,
                x: Double(disp.frame.origin.x),
                y: Double(disp.frame.origin.y)
            ))
        }
        for win in content.windows {
            guard win.isOnScreen,
                  win.windowLayer == 0,
                  win.frame.width >= 200,
                  win.frame.height >= 140,
                  let owningApp = win.owningApplication,
                  !owningApp.applicationName.isEmpty
            else { continue }

            let appName = owningApp.applicationName
            let bundleID = owningApp.bundleIdentifier
            if excludedBundleIDs.contains(bundleID)
                || bundleID.hasPrefix("com.apple.wallpaper")
                || excludedAppNames.contains(appName)
            {
                continue
            }

            let rawTitle = (win.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if rawTitle == "Offscreen Wallpaper Window"
                || rawTitle == "Wallpaper"
                || rawTitle == "Desktop"
                || rawTitle == "Item-0"
                || rawTitle.contains("::")
            {
                continue
            }

            // Skip untitled Finder desktop backdrop windows that span almost the whole screen
            if bundleID == "com.apple.finder" && rawTitle.isEmpty {
                continue
            }

            windows.append(ScreenSourceInfo(
                id: String(win.windowID),
                kind: "window",
                title: rawTitle.isEmpty ? appName : rawTitle,
                appName: appName,
                width: Int(win.frame.width.rounded()),
                height: Int(win.frame.height.rounded()),
                x: Double(win.frame.origin.x),
                y: Double(win.frame.origin.y)
            ))
        }
    }

    let payload = SourcesResponse(
        screenRecordingGranted: screenGranted,
        accessibilityGranted: accessGranted,
        displays: displays,
        windows: windows
    )
    if let data = try? JSONEncoder().encode(payload),
       let json = String(data: data, encoding: .utf8)
    {
        print(json)
    }
}

struct PermissionStatusResponse: Codable {
    let screenRecordingGranted: Bool
    let accessibilityGranted: Bool
}

func requestPermissions(scope: String) {
    var screenGranted = CGPreflightScreenCaptureAccess()
    var accessGranted = AXIsProcessTrusted()

    if scope == "screen" || scope == "all" {
        if !screenGranted {
            _ = CGRequestScreenCaptureAccess()
            screenGranted = CGPreflightScreenCaptureAccess()
            if !screenGranted,
               let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
            {
                NSWorkspace.shared.open(url)
            }
        }
    }

    if scope == "accessibility" || scope == "all" {
        if !accessGranted {
            let promptKey = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
            let opts = [promptKey: true] as CFDictionary
            accessGranted = AXIsProcessTrustedWithOptions(opts)
            if !accessGranted,
               let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            {
                NSWorkspace.shared.open(url)
            }
        }
    }

    let payload = PermissionStatusResponse(
        screenRecordingGranted: screenGranted,
        accessibilityGranted: accessGranted
    )
    if let data = try? JSONEncoder().encode(payload),
       let json = String(data: data, encoding: .utf8)
    {
        print(json)
    }
}

func argValue(_ flag: String, in args: [String]) -> String? {
    guard let idx = args.firstIndex(of: flag), idx + 1 < args.count else { return nil }
    return args[idx + 1]
}

let args = CommandLine.arguments
let semaphore = DispatchSemaphore(value: 0)

if args.contains("--list-sources") {
    Task {
        await listSources()
        semaphore.signal()
    }
    semaphore.wait()
    exit(0)
}

if args.contains("--request-permissions") {
    let scope = argValue("--permission", in: args) ?? "all"
    requestPermissions(scope: scope)
    exit(0)
}

if args.contains("--stream") {
    let sourceKind = argValue("--source-kind", in: args) ?? "display"
    let sourceId = argValue("--source-id", in: args)
    let maxWidth = Int(argValue("--max-width", in: args) ?? "") ?? 1280
    let fps = Int(argValue("--fps", in: args) ?? "") ?? 90
    let bitrate = Int(argValue("--bitrate", in: args) ?? "") ?? 5_000_000

    let writer = FramePacketWriter()
    let encoder = H264Encoder(fps: fps, bitrate: bitrate, writer: writer)
    let probe = CursorContextProbe(writer: writer)
    let injector = InputInjector(contextProbe: probe)
    let coordinator = ScreenCaptureCoordinator(encoder: encoder, injector: injector, maxWidth: maxWidth, fps: fps)

    Task {
        do {
            try await coordinator.start(sourceKind: sourceKind, sourceId: sourceId)
        } catch {
            fputs("Failed to start capture: \(error.localizedDescription)\n", stderr)
            exit(1)
        }
    }

    // Read newline-delimited JSON input commands from stdin on a background thread.
    DispatchQueue.global(qos: .userInteractive).async {
        let decoder = JSONDecoder()
        while let line = readLine(strippingNewline: true) {
            guard let data = line.data(using: .utf8),
                  let cmd = try? decoder.decode(InputCommand.self, from: data)
            else { continue }
            if cmd.type == "switchSource" {
                let nextKind = cmd.sourceKind ?? "display"
                let nextId = cmd.sourceId
                Task {
                    try? await coordinator.start(sourceKind: nextKind, sourceId: nextId)
                }
            } else if cmd.type == "requestKeyFrame" {
                encoder.requestKeyframe()
            } else {
                injector.handle(cmd)
            }
        }
        encoder.stop()
        exit(0)
    }

    dispatchMain()
}

fputs("Usage: dimo-screen-helper --list-sources | --stream [--source-kind display|window] [--source-id ID] [--max-width 1280] [--fps 30] [--bitrate 2500000]\n", stderr)
exit(2)
