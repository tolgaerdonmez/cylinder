// The fake hub as a command: `fake-hub --help`.
import FakeHub
import Foundation

exit(await FakeHubCommand.run(Array(CommandLine.arguments.dropFirst())))
