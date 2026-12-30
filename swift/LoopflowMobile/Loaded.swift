import Loopflow

/// A read that is loading, failed or here.
public enum Loaded<Value> {
    case loading, failed(FailureText), value(Value)
}
