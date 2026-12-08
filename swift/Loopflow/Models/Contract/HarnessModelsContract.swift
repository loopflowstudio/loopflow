public enum ModelSwitchCapability: String, Codable, Sendable {
    case liveModelSwitch = "live_model_switch"
    case restartRequired = "restart_required"
}

public struct HarnessModelOption: Codable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let monospace: Bool
    public let isDefault: Bool

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, label, monospace, isDefault = "is_default"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        label = try fields.decode(String.self, forKey: .label)
        monospace = try fields.decode(Bool.self, forKey: .monospace)
        isDefault = try fields.decode(Bool.self, forKey: .isDefault)
    }
}

public struct HarnessCatalogEntry: Codable, Equatable, Sendable {
    public let harness: String
    public let label: String
    public let installed: Bool
    public let modelSwitch: ModelSwitchCapability
    public let models: [HarnessModelOption]
    public let modelsError: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case harness, label, installed, modelSwitch = "model_switch", models, modelsError = "models_error"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        harness = try fields.decode(String.self, forKey: .harness)
        label = try fields.decode(String.self, forKey: .label)
        installed = try fields.decode(Bool.self, forKey: .installed)
        modelSwitch = try fields.decode(ModelSwitchCapability.self, forKey: .modelSwitch)
        models = try fields.decode([HarnessModelOption].self, forKey: .models)
        modelsError = try fields.decode(String?.self, forKey: .modelsError)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(harness, forKey: .harness)
        try fields.encode(label, forKey: .label)
        try fields.encode(installed, forKey: .installed)
        try fields.encode(modelSwitch, forKey: .modelSwitch)
        try fields.encode(models, forKey: .models)
        try fields.encode(modelsError, forKey: .modelsError)
    }
}

public struct HarnessCatalog: Codable, Equatable, Sendable {
    public let harnesses: [HarnessCatalogEntry]
    public let observedAt: Int64

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case harnesses, observedAt = "observed_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        harnesses = try fields.decode([HarnessCatalogEntry].self, forKey: .harnesses)
        observedAt = try fields.decode(Int64.self, forKey: .observedAt)
    }
}

public enum SessionSwitchOutcome: String, Codable, Sendable {
    case alreadyActive = "already_active"
    case switchedLive = "switched_live"
    case afterTurn = "after_turn"
    case updatedForNextStart = "updated_for_next_start"
    case restarted
}

public struct SessionSwitchResult: Codable, Equatable, Sendable {
    public let sessionId: String
    public let outcome: SessionSwitchOutcome
    public let harness: String
    public let model: String?
    public let receipt: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case sessionId = "session_id", outcome, harness, model, receipt
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        sessionId = try fields.decode(String.self, forKey: .sessionId)
        outcome = try fields.decode(SessionSwitchOutcome.self, forKey: .outcome)
        harness = try fields.decode(String.self, forKey: .harness)
        model = try fields.decode(String?.self, forKey: .model)
        receipt = try fields.decode(String?.self, forKey: .receipt)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(sessionId, forKey: .sessionId)
        try fields.encode(outcome, forKey: .outcome)
        try fields.encode(harness, forKey: .harness)
        try fields.encode(model, forKey: .model)
        try fields.encode(receipt, forKey: .receipt)
    }
}
