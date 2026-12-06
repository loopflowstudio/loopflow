import Foundation
import Loopflow

struct MobileSteerReceipt: Decodable {
    struct Delivery: Decodable {
        enum Reached: String, Decodable { case owner, shared, here }
        let reached: Reached
        let runsOn: MachineRef?
        let sentence: String
        let sessions: [MobileSessionDelivery]

        private enum CodingKeys: String, CodingKey { case reached, runsOn = "runs_on", sentence, sessions }

        init(from decoder: any Decoder) throws {
            let fields = try decoder.container(keyedBy: CodingKeys.self)
            reached = try fields.decode(Reached.self, forKey: .reached)
            runsOn = try fields.decode(MachineRef?.self, forKey: .runsOn)
            sentence = try fields.decode(String.self, forKey: .sentence)
            sessions = try fields.decode([MobileSessionDelivery].self, forKey: .sessions)
        }
    }

    let identifier: String?
    let steerID: String
    let delivery: Delivery

    private enum CodingKeys: String, CodingKey { case identifier, steerID = "steer_id", delivery }

    init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        identifier = try fields.decode(String?.self, forKey: .identifier)
        steerID = try fields.decode(String.self, forKey: .steerID)
        delivery = try fields.decode(Delivery.self, forKey: .delivery)
    }
}

struct MobileSteerReaders: Decodable {
    let sessions: [MobileSessionDelivery]
    let summary: String?

    private enum CodingKeys: String, CodingKey { case sessions, summary }

    init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        sessions = try fields.decode([MobileSessionDelivery].self, forKey: .sessions)
        summary = try fields.decode(String?.self, forKey: .summary)
    }
}

struct MobileSessionDelivery: Decodable {
    let session: String
    let sentence: String
}
