import ApprovalProtocol
import Foundation
import Testing

@testable import HubClient

@Suite struct EndpointTests {
    private func refusal(_ address: String, _ platform: DevicePlatform) -> HubEndpointError? {
        do throws(HubEndpointError) {
            _ = try HubEndpoint.parse(address, platform: platform)
            return nil
        } catch {
            return error
        }
    }

    @Test(arguments: [DevicePlatform.ios, .macos])
    func https(platform: DevicePlatform) throws {
        let address = "https://mac.example-tailnet.ts.net:8443"
        let endpoint = try HubEndpoint.parse(address, platform: platform)
        #expect(endpoint == .https(URL(string: address)!))
        #expect(endpoint.description == address)
        #expect(try HubEndpoint.parse(address + "/", platform: platform) == endpoint)
    }

    @Test func macOnlyForms() throws {
        for address in ["http://127.0.0.1:7717", "http://[::1]:7717", "unix:/Users/me/a folder/hub.sock"] {
            #expect(try HubEndpoint.parse(address, platform: .macos).description == address)
            #expect(refusal(address, .ios) == .notAllowedOnThisPlatform)
            #expect(refusal(address, DevicePlatform(rawValue: "later")) == .notAllowedOnThisPlatform)
        }
    }

    @Test(arguments: [
        "http://mac.example-tailnet.ts.net", "http://localhost:7717", "http://127.0.0.1.example.com",
        "http://0.0.0.0:7717", "http://127.1:7717", "http://192.168.1.2",
    ])
    func plainHTTPElsewhere(address: String) {
        #expect(refusal(address, .macos) == .notAllowedOnThisPlatform)
        #expect(refusal(address, .ios) == .notAllowedOnThisPlatform)
    }

    @Test(arguments: [
        "", " ", "https://", "https:///v1", "https://host/path", "https://host?x=1", "https://host#x",
        "https://user@host", "https://user:pw@host", "https://127.0.0.1@evil.example", "https://host:0",
        "https://host:99999", "https://ho st", "https://höst", "https://host%2Fx", "https://host\r\nX: 1",
        "ftp://host", "host:8443", "unix:", "unix:/", "unix:relative/path", "unix:/a\nb",
    ])
    func malformed(address: String) {
        #expect(refusal(address, .macos) == .malformed)
        #expect(refusal(address, .ios) == .malformed)
    }
}
