// The target contracts reject extra fields. The ordinary keyed container
// only exposes recognized keys, so inspect the wire keys before decoding.
extension Decoder {
    func contractFields<Key: CodingKey & CaseIterable>(_ type: Key.Type) throws -> KeyedDecodingContainer<Key> {
        try rejectUnknownContractFields(except: Key.allCases)
        return try container(keyedBy: type)
    }

    func rejectUnknownContractFields<Keys: Sequence>(except keys: Keys) throws where Keys.Element: CodingKey {
        try rejectUnknownContractFields(except: keys.map(\.stringValue))
    }

    func rejectUnknownContractFields(except keys: [String]) throws {
        let allowed = Set(keys)
        let fields = try container(keyedBy: ContractKey.self)
        if let unexpected = fields.allKeys.first(where: { !allowed.contains($0.stringValue) }) {
            throw DecodingError.dataCorruptedError(
                forKey: unexpected, in: fields, debugDescription: "Unknown contract field"
            )
        }
    }
}

private struct ContractKey: CodingKey {
    let stringValue: String
    var intValue: Int? { nil }

    init(stringValue: String) { self.stringValue = stringValue }
    init?(intValue: Int) { return nil }
}

extension WorkId: CodingKeyRepresentable {
    public var codingKey: any CodingKey { ContractKey(stringValue: rawValue) }

    public init?<Key: CodingKey>(codingKey: Key) {
        self.init(codingKey.stringValue)
    }
}

extension MachineRef {
    private enum ContractKeys: String, CodingKey, CaseIterable {
        case id, label
    }

    // Leave historical MachineRef decoding and encoding unchanged.
    static func decodeContract(from decoder: Decoder) throws -> Self {
        let fields = try decoder.contractFields(ContractKeys.self)
        return Self(id: try fields.decode(String?.self, forKey: .id),
                    label: try fields.decode(String?.self, forKey: .label))
    }

    func encodeContract(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: ContractKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(label, forKey: .label)
    }
}
