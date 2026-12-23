import AVFoundation
import Foundation

private final class ArchivoAudio {
    private let archivo: AVAudioFile
    private let conversor: AVAudioConverter
    private let salida: AVAudioFormat
    private var agotado = false
    let total: Int64

    init?(_ ruta: String) {
        guard let salida = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000,
                                         channels: 1, interleaved: true),
              let archivo = try? AVAudioFile(forReading: URL(fileURLWithPath: ruta)) else { return nil }
        let origen = archivo.processingFormat
        guard origen.sampleRate.isFinite, (4_000...384_000).contains(origen.sampleRate),
              origen.channelCount > 0, origen.channelCount <= 64, archivo.length > 0,
              let conversor = AVAudioConverter(from: origen, to: salida) else { return nil }
        self.archivo = archivo
        self.conversor = conversor
        self.salida = salida
        total = Int64((Double(archivo.length) * 16000 / origen.sampleRate).rounded(.up))
    }

    func leer(_ destino: UnsafeMutablePointer<Int16>, _ capacidad: Int32) -> Int32 {
        if agotado || capacidad <= 0 { return 0 }
        let origen = archivo.processingFormat
        for _ in 0..<8 {
            guard let buffer = AVAudioPCMBuffer(pcmFormat: salida, frameCapacity: AVAudioFrameCount(capacidad))
            else { return -1 }
            var error: NSError?
            var fallo = false
            let estado = conversor.convert(to: buffer, error: &error) { [archivo] pedidos, bandera in
                if archivo.framePosition >= archivo.length {
                    bandera.pointee = .endOfStream
                    return nil
                }
                guard let bloque = AVAudioPCMBuffer(pcmFormat: origen, frameCapacity: max(pedidos, 4096)),
                      (try? archivo.read(into: bloque)) != nil else {
                    fallo = true
                    bandera.pointee = .endOfStream
                    return nil
                }
                if bloque.frameLength == 0 {
                    bandera.pointee = .endOfStream
                    return nil
                }
                bandera.pointee = .haveData
                return bloque
            }
            if fallo || estado == .error || error != nil { return -1 }
            if estado == .endOfStream { agotado = true }
            let n = Int(buffer.frameLength)
            if n > 0, let canal = buffer.int16ChannelData?[0] {
                destino.update(from: canal, count: n)
                return Int32(n)
            }
            if agotado { return 0 }
        }
        return -1
    }
}

@_cdecl("voz_archivo_abrir")
public func archivoAbrir(_ ruta: UnsafePointer<CChar>, _ total: UnsafeMutablePointer<Int64>) -> UnsafeMutableRawPointer? {
    guard let archivo = ArchivoAudio(String(cString: ruta)) else { return nil }
    total.pointee = archivo.total
    return Unmanaged.passRetained(archivo).toOpaque()
}

@_cdecl("voz_archivo_leer")
public func archivoLeer(_ p: UnsafeMutableRawPointer, _ dst: UnsafeMutablePointer<Int16>, _ capacidad: Int32) -> Int32 {
    Unmanaged<ArchivoAudio>.fromOpaque(p).takeUnretainedValue().leer(dst, capacidad)
}

@_cdecl("voz_archivo_soltar")
public func archivoSoltar(_ p: UnsafeMutableRawPointer) {
    Unmanaged<ArchivoAudio>.fromOpaque(p).release()
}
