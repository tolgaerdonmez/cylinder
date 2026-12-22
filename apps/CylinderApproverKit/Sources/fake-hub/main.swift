// The fake hub as a command. Step 5 (FakeHub) writes its options and output.
import FakeHub
import Foundation

let scenes = FakeScene.allCases.map(\.rawValue).joined(separator: ", ")
FileHandle.standardError.write(Data("fake-hub: not built yet. Its scenes will be: \(scenes)\n".utf8))
exit(1)
