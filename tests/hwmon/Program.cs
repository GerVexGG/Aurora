using System.Reflection;
using LibreHardwareMonitor.Hardware;
using NexusHwMon;

bool fail = false;
var first = Fixture.Create<IHardware>((method, _) => method switch
{
    "Update" when fail => throw new IOException("synthetic update failure"),
    "Update" => null,
    "get_SubHardware" => Array.Empty<IHardware>(),
    "get_Sensors" => new[] { Fixture.Create<ISensor>((name, _) => name == "get_Value" ? 61f : null) },
    _ => throw new InvalidOperationException(method)
});
var second = Fixture.Create<IHardware>((method, _) => method switch
{
    "Update" => null,
    "get_SubHardware" => Array.Empty<IHardware>(),
    "get_Sensors" => new[] { Fixture.Create<ISensor>((name, _) => name == "get_Value" ? 0f : null) },
    _ => throw new InvalidOperationException(method)
});
var computer = Fixture.Create<IComputer>((method, args) =>
{
    if (method != "Traverse" || args is not [UpdateVisitor visitor])
        throw new InvalidOperationException(method);
    visitor.VisitHardware(first);
    visitor.VisitHardware(second);
    return null;
});
var read = typeof(UpdateVisitor).Assembly.GetType("NexusHwMon.Program")!
    .GetMethod("GetAllSensorsRecursive", BindingFlags.NonPublic | BindingFlags.Static)!;
var cycle = new UpdateVisitor();
float?[] Values(IHardware hardware) =>
    ((IEnumerable<ISensor>)read.Invoke(null, [hardware, cycle])!).Select(sensor => sensor.Value).ToArray();

cycle.VisitComputer(computer);
if (cycle.Partial || !Values(first).SequenceEqual(new float?[] { 61f }))
    throw new InvalidOperationException("The healthy device was not measured.");

fail = true;
cycle.VisitComputer(computer);
if (!cycle.Partial || Values(first).Length != 0 || !Values(second).SequenceEqual(new float?[] { 0f }))
    throw new InvalidOperationException("A stale sensor was published, or an independent zero disappeared.");

fail = false;
cycle.VisitComputer(computer);
if (cycle.Partial || !Values(first).SequenceEqual(new float?[] { 61f }))
    throw new InvalidOperationException("The device did not recover on the next cycle.");

Console.WriteLine("PASS update failure, independent zero, and recovery");

public class Fixture : DispatchProxy
{
    private Func<string, object?[]?, object?> call = null!;

    public static T Create<T>(Func<string, object?[]?, object?> handler) where T : class
    {
        var instance = DispatchProxy.Create<T, Fixture>();
        ((Fixture)(object)instance).call = handler;
        return instance;
    }

    protected override object? Invoke(MethodInfo? method, object?[]? args) =>
        call(method!.Name, args);
}
