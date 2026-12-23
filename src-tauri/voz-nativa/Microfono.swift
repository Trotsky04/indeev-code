import AVFoundation
import Foundation

private final class Microfono: @unchecked Sendable {
    private let engine = AVAudioEngine()
    private let engineLock = NSLock()
    private let anillo: OpaquePointer
    private var siguiente: AVAudioFramePosition?
    private var detenido = false
    private var observador: NSObjectProtocol?
    let frecuencia: Int32

    init?() {
        let entrada = engine.inputNode
        let formato = entrada.outputFormat(forBus: 0)
        guard formato.sampleRate.isFinite, (8_000...192_000).contains(formato.sampleRate),
              formato.channelCount > 0, formato.channelCount <= 64,
              formato.commonFormat == .pcmFormatFloat32, let anillo = voz_anillo_crear()
        else { return nil }
        self.anillo = anillo
        frecuencia = Int32(formato.sampleRate.rounded())
        observador = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange, object: engine, queue: nil
        ) { [weak self] _ in
            if let self { voz_anillo_marcar(self.anillo, -1) }
        }
        entrada.installTap(onBus: 0, bufferSize: 1024, format: nil) { [weak self] buffer, tiempo in
            self?.recibir(buffer, tiempo)
        }
        do {
            try engine.start()
        } catch {
            detener()
            return nil
        }
    }

    private func recibir(_ buffer: AVAudioPCMBuffer, _ tiempo: AVAudioTime) {
        guard voz_anillo_activo(anillo) else { return }
        let canales = buffer.format.channelCount
        let freq = buffer.format.sampleRate
        guard canales > 0, canales <= 64, let muestras = buffer.floatChannelData,
              freq.isFinite, freq.rounded() == Double(frecuencia) else {
            voz_anillo_marcar(anillo, -1)
            return
        }
        if let siguiente, tiempo.isSampleTimeValid, siguiente != tiempo.sampleTime {
            voz_anillo_marcar(anillo, -2)
            return
        }
        if tiempo.isSampleTimeValid {
            siguiente = tiempo.sampleTime + AVAudioFramePosition(buffer.frameLength)
        }
        voz_anillo_escribir(anillo, muestras, Int32(buffer.frameLength), Int32(canales),
                           buffer.format.isInterleaved)
    }

    func leer(_ dst: UnsafeMutablePointer<Float>, _ capacidad: Int32) -> Int32 {
        voz_anillo_leer(anillo, dst, capacidad)
    }

    func cantidad() -> Int32 { voz_anillo_cantidad(anillo) }

    func detener() {
        engineLock.lock()
        defer { engineLock.unlock() }
        if !detenido {
            detenido = true
            voz_anillo_detener(anillo)
            engine.stop()
            engine.inputNode.removeTap(onBus: 0)
        }
    }

    deinit {
        detener()
        if let observador { NotificationCenter.default.removeObserver(observador) }
        voz_anillo_liberar(anillo)
    }
}

private final class PermisoMic: @unchecked Sendable {
    private let lock = NSLock()
    private var estado: Int32 = 0

    func fijar(_ estado: Int32) {
        lock.lock()
        self.estado = estado
        lock.unlock()
    }

    func consultar() -> Int32 {
        lock.lock()
        defer { lock.unlock() }
        return estado
    }
}

@_cdecl("voz_micro_permiso")
public func microPermiso() -> UnsafeMutableRawPointer {
    let permiso = PermisoMic()
    switch AVCaptureDevice.authorizationStatus(for: .audio) {
    case .authorized: permiso.fijar(1)
    case .notDetermined:
        AVCaptureDevice.requestAccess(for: .audio) { [weak permiso] otorgado in
            permiso?.fijar(otorgado ? 1 : -1)
        }
    default: permiso.fijar(-1)
    }
    return Unmanaged.passRetained(permiso).toOpaque()
}

@_cdecl("voz_micro_permiso_estado")
public func microPermisoEstado(_ p: UnsafeMutableRawPointer) -> Int32 {
    Unmanaged<PermisoMic>.fromOpaque(p).takeUnretainedValue().consultar()
}

@_cdecl("voz_micro_permiso_soltar")
public func microPermisoSoltar(_ p: UnsafeMutableRawPointer) {
    Unmanaged<PermisoMic>.fromOpaque(p).release()
}

@_cdecl("voz_micro_abrir")
public func microAbrir(_ frecuencia: UnsafeMutablePointer<Int32>) -> UnsafeMutableRawPointer? {
    guard let micro = Microfono() else { return nil }
    frecuencia.pointee = micro.frecuencia
    return Unmanaged.passRetained(micro).toOpaque()
}

@_cdecl("voz_micro_leer")
public func microLeer(_ p: UnsafeMutableRawPointer, _ dst: UnsafeMutablePointer<Float>, _ capacidad: Int32) -> Int32 {
    Unmanaged<Microfono>.fromOpaque(p).takeUnretainedValue().leer(dst, capacidad)
}

@_cdecl("voz_micro_detener")
public func microDetener(_ p: UnsafeMutableRawPointer) {
    Unmanaged<Microfono>.fromOpaque(p).takeUnretainedValue().detener()
}

@_cdecl("voz_micro_soltar")
public func microSoltar(_ p: UnsafeMutableRawPointer) {
    Unmanaged<Microfono>.fromOpaque(p).release()
}

@_cdecl("voz_micro_cantidad")
public func microCantidad(_ p: UnsafeMutableRawPointer) -> Int32 {
    Unmanaged<Microfono>.fromOpaque(p).takeUnretainedValue().cantidad()
}
