import CoreML
import CoreVideo
import Foundation

private let side = 800
private let count = side * side

private enum InpaintError: Error { case invalidInput, invalidOutput, pixelBuffer }

private func buffer(_ format: OSType, write: (UnsafeMutableRawPointer, Int) -> Void) throws -> CVPixelBuffer {
    var result: CVPixelBuffer?
    guard CVPixelBufferCreate(nil, side, side, format, nil, &result) == kCVReturnSuccess,
          let result, CVPixelBufferLockBaseAddress(result, []) == kCVReturnSuccess else {
        throw InpaintError.pixelBuffer
    }
    defer { CVPixelBufferUnlockBaseAddress(result, []) }
    guard let base = CVPixelBufferGetBaseAddress(result) else { throw InpaintError.pixelBuffer }
    write(base, CVPixelBufferGetBytesPerRow(result))
    return result
}

private func inpaint(modelURL: URL) throws {
    let input = try FileHandle.standardInput.readToEnd() ?? Data()
    guard input.count == count * 4 else { throw InpaintError.invalidInput }
    let image = try buffer(kCVPixelFormatType_32BGRA) { base, stride in
        for y in 0..<side {
            let row = base.advanced(by: y * stride).assumingMemoryBound(to: UInt8.self)
            for x in 0..<side {
                let index = (y * side + x) * 3
                row[x * 4] = input[index + 2]
                row[x * 4 + 1] = input[index + 1]
                row[x * 4 + 2] = input[index]
                row[x * 4 + 3] = 255
            }
        }
    }
    let mask = try buffer(kCVPixelFormatType_OneComponent8) { base, stride in
        input.withUnsafeBytes { bytes in
            guard let start = bytes.baseAddress else { return }
            for y in 0..<side {
                base.advanced(by: y * stride).copyMemory(
                    from: start.advanced(by: count * 3 + y * side), byteCount: side
                )
            }
        }
    }
    let model = try MLModel(contentsOf: modelURL)
    let provider = try MLDictionaryFeatureProvider(dictionary: [
        "image": MLFeatureValue(pixelBuffer: image),
        "mask": MLFeatureValue(pixelBuffer: mask)
    ])
    guard let output = try model.prediction(from: provider).featureValue(for: "output")?.imageBufferValue,
          CVPixelBufferGetWidth(output) == side, CVPixelBufferGetHeight(output) == side,
          CVPixelBufferGetPixelFormatType(output) == kCVPixelFormatType_32BGRA,
          CVPixelBufferLockBaseAddress(output, .readOnly) == kCVReturnSuccess else {
        throw InpaintError.invalidOutput
    }
    defer { CVPixelBufferUnlockBaseAddress(output, .readOnly) }
    guard let base = CVPixelBufferGetBaseAddress(output) else { throw InpaintError.invalidOutput }
    let stride = CVPixelBufferGetBytesPerRow(output)
    var rgb = Data(count: count * 3)
    rgb.withUnsafeMutableBytes { (bytes: UnsafeMutableRawBufferPointer) in
        for y in 0..<side {
            let row = base.advanced(by: y * stride).assumingMemoryBound(to: UInt8.self)
            for x in 0..<side {
                let index = (y * side + x) * 3
                bytes[index] = row[x * 4 + 2]
                bytes[index + 1] = row[x * 4 + 1]
                bytes[index + 2] = row[x * 4]
            }
        }
    }
    try FileHandle.standardOutput.write(contentsOf: rgb)
}

do {
    let args = CommandLine.arguments
    if args.count == 4, args[1] == "compile" {
        let compiled = try MLModel.compileModel(at: URL(fileURLWithPath: args[2]))
        defer { try? FileManager.default.removeItem(at: compiled) }
        try FileManager.default.copyItem(at: compiled, to: URL(fileURLWithPath: args[3]))
    } else if args.count == 2 {
        try inpaint(modelURL: URL(fileURLWithPath: args[1]))
    } else {
        throw InpaintError.invalidInput
    }
} catch {
    // Keep model failures separate from image output and avoid printing input-dependent data.
    FileHandle.standardError.write(Data("Core ML inpainting failed.\n".utf8))
    exit(1)
}
