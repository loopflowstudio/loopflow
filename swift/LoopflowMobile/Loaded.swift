/// A read that is loading, failed or here.
public enum Loaded<Value> {
    case loading, failed(String), value(Value)
}
