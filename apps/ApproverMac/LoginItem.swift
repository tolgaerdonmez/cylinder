import Observation
import ServiceManagement

/// "Start at login". Off until the owner turns it on: only `set` registers anything.
@MainActor
@Observable
final class LoginItem {
    /// The system's list of login items, or a stand-in for it.
    protocol Service {
        var status: SMAppService.Status { get }
        func register() throws
        func unregister() throws
    }

    private(set) var isOn = false
    /// It is on the list, and the owner has to allow it in System Settings.
    private(set) var needsPermission = false
    private(set) var problem: String?
    @ObservationIgnored private let service: any Service

    init(service: any Service = SMAppService.mainApp) {
        self.service = service
        refresh()
    }

    /// The owner can change it in System Settings at any time.
    func refresh() {
        let status = service.status
        needsPermission = status == .requiresApproval
        isOn = status == .enabled || needsPermission
    }

    func set(_ on: Bool) {
        problem = nil
        do {
            if on { try service.register() } else { try service.unregister() }
        } catch {
            problem = error.localizedDescription
        }
        refresh()
    }
}

extension SMAppService: LoginItem.Service {}
