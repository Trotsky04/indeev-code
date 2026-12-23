import AVFoundation
import Foundation

#if !VOZ_SIN_SPEECH && canImport(Speech) && compiler(>=6.2)
import Speech

@available(macOS 26.0, *)
private func preparar(_ idioma: String) async -> (Int32, SpeechTranscriber?) {
    guard SpeechTranscriber.isAvailable else { return (0, nil) }
    guard let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: idioma))
    else { return (2, nil) }
    let transcriptor = SpeechTranscriber(locale: locale, transcriptionOptions: [],
                                         reportingOptions: [.volatileResults], attributeOptions: [])
    guard await AssetInventory.status(forModules: [transcriptor]) == .installed else { return (3, nil) }
    return (1, transcriptor)
}

private final class Consulta<T: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var valor: T?
    private let listo = DispatchSemaphore(value: 0)

    func completar(_ valor: T) {
        lock.lock()
        self.valor = valor
        lock.unlock()
        listo.signal()
    }

    func esperar() -> T? {
        guard listo.wait(timeout: .now() + 2) == .success else { return nil }
        lock.lock()
        defer { lock.unlock() }
        return valor
    }
}

@available(macOS 26.0, *)
private final class Apple: @unchecked Sendable {
    private struct Resultado {
        var inicio: Int64
        var fin: Int64
        var final: Bool
        var utf8: [UInt8]
    }

    private let lock = NSLock()
    private var resultados: [Resultado] = []
    private var estado: Int32 = 0
    private let entrada: AsyncStream<AnalyzerInput>.Continuation
    private let analyzer: SpeechAnalyzer
    private var trabajo: Task<Void, Never>?
    private let pcm = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000,
                                     channels: 1, interleaved: false)!
    private let formato: AVAudioFormat
    private let conversor: AVAudioConverter?

    init?(_ transcriptor: SpeechTranscriber, _ formato: AVAudioFormat) {
        self.formato = formato
        if pcm == formato {
            conversor = nil
        } else {
            guard let nuevo = AVAudioConverter(from: pcm, to: formato) else { return nil }
            conversor = nuevo
        }
        analyzer = SpeechAnalyzer(modules: [transcriptor])
        let (secuencia, entrada) = AsyncStream.makeStream(of: AnalyzerInput.self, bufferingPolicy: .bufferingOldest(64))
        self.entrada = entrada
        let analyzer = self.analyzer
        trabajo = Task { [weak self] in
            let lector = Task { [weak self] in
                do {
                    for try await resultado in transcriptor.results {
                        let inicio = CMTimeConvertScale(resultado.range.start, timescale: 16_000, method: .default).value
                        let fin = CMTimeConvertScale(CMTimeRangeGetEnd(resultado.range), timescale: 16_000, method: .default).value
                        guard self?.resultado(Resultado(inicio: inicio, fin: fin, final: resultado.isFinal,
                                                       utf8: Array(String(resultado.text.characters).utf8))) == true
                        else { return false }
                    }
                    return true
                } catch {
                    return false
                }
            }
            await withTaskCancellationHandler {
                do {
                    if try await analyzer.analyzeSequence(secuencia) != nil {
                        try await analyzer.finalizeAndFinishThroughEndOfInput()
                    } else {
                        await analyzer.cancelAndFinishNow()
                    }
                    let ok = await lector.value
                    self?.concluir(ok ? 1 : -1)
                } catch {
                    await analyzer.cancelAndFinishNow()
                    lector.cancel()
                    self?.concluir(-1)
                }
            } onCancel: {
                lector.cancel()
                Task { await analyzer.cancelAndFinishNow() }
            }
        }
    }

    private func concluir(_ codigo: Int32) {
        lock.lock()
        if estado == 0 { estado = codigo }
        lock.unlock()
    }

    private func resultado(_ r: Resultado) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if let anterior = resultados.last, !anterior.final, anterior.inicio == r.inicio {
            resultados.removeLast()
        }
        guard resultados.count < 64, r.utf8.count <= 4096 else {
            estado = -2
            entrada.finish()
            return false
        }
        resultados.append(r)
        return true
    }

    private func encolar(_ buffer: AVAudioPCMBuffer) -> Bool {
        if buffer.frameLength == 0 { return true }
        if case .enqueued = entrada.yield(AnalyzerInput(buffer: buffer)) { return true }
        concluir(-2)
        return false
    }

    func pcm(_ muestras: UnsafePointer<Int16>, _ n: Int32) -> Bool {
        guard n > 0, let buffer = AVAudioPCMBuffer(pcmFormat: pcm, frameCapacity: AVAudioFrameCount(n)),
              let canal = buffer.int16ChannelData?[0] else { return false }
        buffer.frameLength = AVAudioFrameCount(n)
        canal.update(from: muestras, count: Int(n))
        guard let conversor else { return encolar(buffer) }
        return convertir(conversor, buffer)
    }

    private func convertir(_ conversor: AVAudioConverter, _ entrada: AVAudioPCMBuffer?) -> Bool {
        var fuente = entrada
        let capacidad = ceil(Double(entrada?.frameLength ?? 0) * formato.sampleRate / pcm.sampleRate) + 1024
        for _ in 0..<8 {
            guard let salida = AVAudioPCMBuffer(pcmFormat: formato, frameCapacity: AVAudioFrameCount(capacidad))
            else { return false }
            var error: NSError?
            let estado = conversor.convert(to: salida, error: &error) { _, bandera in
                if let buffer = fuente {
                    fuente = nil
                    bandera.pointee = .haveData
                    return buffer
                }
                bandera.pointee = entrada == nil ? .endOfStream : .noDataNow
                return nil
            }
            guard estado != .error, error == nil, encolar(salida) else { return false }

            if estado == .inputRanDry || estado == .endOfStream { return true }
            if salida.frameLength == 0 { return false }
        }
        return false
    }

    func finalizar() {
        if let conversor, !convertir(conversor, nil) { concluir(-1) }
        entrada.finish()
    }

    func siguiente(_ destino: UnsafeMutablePointer<UInt8>, _ capacidad: Int32,
                   _ meta: UnsafeMutablePointer<Int64>) -> Int32 {
        lock.lock()
        defer { lock.unlock() }
        guard !resultados.isEmpty else { return estado == 1 ? -3 : estado }
        let r = resultados.removeFirst()
        guard r.utf8.count <= Int(capacidad) else { return -2 }
        for (i, b) in r.utf8.enumerated() { destino[i] = b }
        meta[0] = r.inicio
        meta[1] = r.fin
        meta[2] = r.final ? 1 : 0
        meta[3] = Int64(r.utf8.count)
        return 1
    }

    deinit {
        entrada.finish()
        trabajo?.cancel()
    }
}
#endif

@_cdecl("voz_apple_disponibilidad")
public func appleDisponibilidad(_ idioma: UnsafePointer<CChar>) -> Int32 {
#if !VOZ_SIN_SPEECH && canImport(Speech) && compiler(>=6.2)
    if #available(macOS 26.0, *) {
        let consulta = Consulta<Int32>()
        let locale = String(cString: idioma)
        let tarea = Task.detached { consulta.completar(await preparar(locale).0) }
        defer { tarea.cancel() }
        return consulta.esperar() ?? 0
    }
#endif
    return 0
}

@_cdecl("voz_apple_abrir")
public func appleAbrir(_ idioma: UnsafePointer<CChar>) -> UnsafeMutableRawPointer? {
#if !VOZ_SIN_SPEECH && canImport(Speech) && compiler(>=6.2)
    if #available(macOS 26.0, *) {
        let consulta = Consulta<Apple?>()
        let locale = String(cString: idioma)
        let tarea = Task.detached {
            guard let transcriptor = await preparar(locale).1,
                  let formato = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriptor]),
                  !Task.isCancelled else { consulta.completar(nil); return }
            consulta.completar(Apple(transcriptor, formato))
        }
        defer { tarea.cancel() }
        if let valor = consulta.esperar(), let valor { return Unmanaged.passRetained(valor).toOpaque() }
    }
#endif
    return nil
}

@_cdecl("voz_apple_pcm")
public func applePcm(_ ptr: UnsafeMutableRawPointer, _ pcm: UnsafePointer<Int16>, _ n: Int32) -> Int32 {
#if !VOZ_SIN_SPEECH && canImport(Speech) && compiler(>=6.2)
    if #available(macOS 26.0, *) {
        return Unmanaged<Apple>.fromOpaque(ptr).takeUnretainedValue().pcm(pcm, n) ? 1 : 0
    }
#endif
    return 0
}

@_cdecl("voz_apple_finalizar")
public func appleFinalizar(_ ptr: UnsafeMutableRawPointer) {
#if !VOZ_SIN_SPEECH && canImport(Speech) && compiler(>=6.2)
    if #available(macOS 26.0, *) { Unmanaged<Apple>.fromOpaque(ptr).takeUnretainedValue().finalizar() }
#endif
}

@_cdecl("voz_apple_resultado")
public func appleResultado(_ ptr: UnsafeMutableRawPointer, _ dst: UnsafeMutablePointer<UInt8>, _ n: Int32,
                            _ meta: UnsafeMutablePointer<Int64>) -> Int32 {
#if !VOZ_SIN_SPEECH && canImport(Speech) && compiler(>=6.2)
    if #available(macOS 26.0, *) {
        return Unmanaged<Apple>.fromOpaque(ptr).takeUnretainedValue().siguiente(dst, n, meta)
    }
#endif
    return -1
}

@_cdecl("voz_apple_soltar")
public func appleSoltar(_ ptr: UnsafeMutableRawPointer) {
#if !VOZ_SIN_SPEECH && canImport(Speech) && compiler(>=6.2)
    if #available(macOS 26.0, *) { Unmanaged<Apple>.fromOpaque(ptr).release() }
#endif
}
