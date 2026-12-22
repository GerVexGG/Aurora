using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Security.Principal;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using LibreHardwareMonitor.Hardware;
using LibreHardwareMonitor.Hardware.Storage;
using Microsoft.Win32;
using Microsoft.Win32.SafeHandles;

namespace NexusHwMon;

public sealed class UpdateVisitor : IVisitor
{
    private readonly HashSet<IHardware> updated = new(ReferenceEqualityComparer.Instance);
    public bool Partial { get; private set; }

    public void VisitComputer(IComputer computer)
    {
        updated.Clear();
        Partial = false;
        computer.Traverse(this);
    }

    public bool HasCurrentReadings(IHardware hardware) => updated.Contains(hardware);

    public void VisitHardware(IHardware hardware)
    {
        try
        {
            hardware.Update();
            updated.Add(hardware);
        }
        catch
        {
            Partial = true;
        }
        foreach (var subHardware in hardware.SubHardware)
        {
            subHardware.Accept(this);
        }
    }

    public void VisitSensor(ISensor sensor) { }
    public void VisitParameter(IParameter parameter) { }
}

public sealed class CoreTempDto
{
    [JsonPropertyName("name")]
    public string Name { get; set; } = "";

    [JsonPropertyName("temp_c")]
    public float TempC { get; set; }
}

public sealed class CpuTelemetryDto
{
    [JsonPropertyName("name")]
    public string Name { get; set; } = "Процессор";

    [JsonPropertyName("package_temp_c")]
    public float? PackageTempC { get; set; }

    [JsonPropertyName("package_temp_sensor")]
    public string? PackageTempSensor { get; set; }

    [JsonPropertyName("package_temp_unavailable")]
    public string? PackageTempUnavailable { get; set; }

    [JsonPropertyName("max_core_temp_c")]
    public float? MaxCoreTempC { get; set; }

    [JsonPropertyName("avg_clock_mhz")]
    public float? AvgClockMhz { get; set; }

    [JsonPropertyName("power_watts")]
    public float? PowerWatts { get; set; }

    [JsonPropertyName("voltage_v")]
    public float? VoltageV { get; set; }

    [JsonPropertyName("core_temps")]
    public List<CoreTempDto> CoreTemps { get; set; } = new();
}

public sealed class GpuTelemetryDto
{
    [JsonPropertyName("name")]
    public string Name { get; set; } = "Видеокарта";

    [JsonPropertyName("core_temp_c")]
    public float? CoreTempC { get; set; }

    [JsonPropertyName("hotspot_temp_c")]
    public float? HotspotTempC { get; set; }

    [JsonPropertyName("memory_temp_c")]
    public float? MemoryTempC { get; set; }

    [JsonPropertyName("core_clock_mhz")]
    public float? CoreClockMhz { get; set; }

    [JsonPropertyName("memory_clock_mhz")]
    public float? MemoryClockMhz { get; set; }

    [JsonPropertyName("fan_rpm")]
    public float? FanRpm { get; set; }

    [JsonPropertyName("fan_percent")]
    public float? FanPercent { get; set; }

    [JsonPropertyName("power_watts")]
    public float? PowerWatts { get; set; }

    [JsonPropertyName("voltage_v")]
    public float? VoltageV { get; set; }

    [JsonPropertyName("load_percent")]
    public float? LoadPercent { get; set; }

    [JsonPropertyName("vendor")]
    public string Vendor { get; set; } = "";

    [JsonPropertyName("vram_used_mb")]
    public float? VramUsedMb { get; set; }

    [JsonPropertyName("vram_total_mb")]
    public float? VramTotalMb { get; set; }

    [JsonPropertyName("vram_used_percent")]
    public float? VramUsedPercent { get; set; }

    [JsonPropertyName("d3d_shared_mb")]
    public float? D3dSharedMb { get; set; }

    [JsonPropertyName("memory_controller_load_percent")]
    public float? MemoryControllerLoadPercent { get; set; }

    [JsonPropertyName("video_engine_load_percent")]
    public float? VideoEngineLoadPercent { get; set; }

    [JsonPropertyName("power_limit_percent")]
    public float? PowerLimitPercent { get; set; }

    [JsonPropertyName("pcie_rx_mb_s")]
    public float? PcieRxMbS { get; set; }

    [JsonPropertyName("pcie_tx_mb_s")]
    public float? PcieTxMbS { get; set; }

    [JsonPropertyName("fans")]
    public List<FanSensorDto> Fans { get; set; } = new();

    [JsonPropertyName("telemetry_source")]
    public string TelemetrySource { get; set; } = "LibreHardwareMonitor";
}

public sealed class FanSensorDto
{
    [JsonPropertyName("name")]
    public string Name { get; set; } = "";

    [JsonPropertyName("rpm")]
    public float Rpm { get; set; }

    [JsonPropertyName("percent")]
    public float? Percent { get; set; }
}

public sealed class TempSensorDto
{
    [JsonPropertyName("name")]
    public string Name { get; set; } = "";

    [JsonPropertyName("temp_c")]
    public float TempC { get; set; }
}

public sealed class StorageTempDto
{
    [JsonPropertyName("name")]
    public string Name { get; set; } = "";

    [JsonPropertyName("temp_c")]
    public float? TempC { get; set; }

    [JsonPropertyName("used_percent")]
    public float? UsedPercent { get; set; }

    [JsonPropertyName("device_id")]
    public int? DeviceId { get; set; }

    [JsonPropertyName("temperature_kind")]
    public string? TemperatureKind { get; set; }

    [JsonPropertyName("temperature_source")]
    public string? TemperatureSource { get; set; }

    [JsonPropertyName("temperature_channels")]
    public List<StorageTemperatureChannelDto> TemperatureChannels { get; } = new();
}

public sealed record StorageTemperatureChannelDto(
    [property: JsonPropertyName("index")] int Index,
    [property: JsonPropertyName("name")] string Name,
    [property: JsonPropertyName("kind")] string Kind,
    [property: JsonPropertyName("temp_c")] float TempC);

public sealed class HardwareTelemetryDto
{
    private static readonly string? SidecarAssemblyVersion = typeof(HardwareTelemetryDto).Assembly.GetName().Version?.ToString();
    private static readonly string? MonitorAssemblyVersion = typeof(Computer).Assembly.GetName().Version?.ToString();

    [JsonPropertyName("sidecar_version")]
    public string? SidecarVersion => SidecarAssemblyVersion;

    [JsonPropertyName("libre_version")]
    public string? LibreVersion => MonitorAssemblyVersion;

    [JsonPropertyName("is_admin")]
    public bool IsAdmin { get; set; }

    [JsonPropertyName("sidecar_online")]
    public bool SidecarOnline { get; set; } = true;

    [JsonPropertyName("timestamp_ms")]
    public long TimestampMs { get; set; }

    [JsonPropertyName("protocol_version")]
    public int ProtocolVersion => 1;

    [JsonPropertyName("sample_sequence")]
    public long SampleSequence { get; set; }

    [JsonPropertyName("partial")]
    public bool Partial { get; set; }

    [JsonPropertyName("cpu")]
    public CpuTelemetryDto Cpu { get; set; } = new();

    [JsonPropertyName("gpus")]
    public List<GpuTelemetryDto> Gpus { get; set; } = new();

    [JsonPropertyName("motherboard_name")]
    public string MotherboardName { get; set; } = "Системная плата";

    [JsonPropertyName("motherboard_temps")]
    public List<TempSensorDto> MotherboardTemps { get; set; } = new();

    [JsonPropertyName("system_fans")]
    public List<FanSensorDto> SystemFans { get; set; } = new();

    [JsonPropertyName("storage_temps")]
    public List<StorageTempDto> StorageTemps { get; set; } = new();
}

internal static class Program
{
    private static readonly ManualResetEventSlim ExitEvent = new(false);

    [DllImport("kernel32.dll", EntryPoint = "CreateFileW", CharSet = CharSet.Unicode, SetLastError = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern SafeFileHandle OpenDevice(string path, uint access, uint share,
        IntPtr security, uint creation, uint flags, IntPtr template);

    private static string CpuPackageUnavailableReason()
    {
        if (!OperatingSystem.IsWindows())
            return "pawnio_device_unavailable";

        // Check only whether the same device used by LibreHardwareMonitor can be opened.
        // The library loads the vendor-signed module and reads the temperature.
        const uint readWrite = 0xC0000000;
        const uint shareReadWrite = 3;
        const uint openExisting = 3;
        using var device = OpenDevice(@"\\?\GLOBALROOT\Device\PawnIO", readWrite,
            shareReadWrite, IntPtr.Zero, openExisting, 0, IntPtr.Zero);
        int error = Marshal.GetLastPInvokeError();
        if (!device.IsInvalid)
            return "sensor_no_reading";

        return error switch
        {
            5 => "pawnio_access_denied",
            577 or 1275 => "pawnio_blocked",
            2 or 3 when PawnIoInstallationAbsent() => "pawnio_not_installed",
            _ => "pawnio_device_unavailable"
        };
    }

    [SupportedOSPlatform("windows")]
    private static bool PawnIoInstallationAbsent()
    {
        try
        {
            using var service = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Services\PawnIO");
            using var product = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO");
            return service is null && product is null;
        }
        catch (Exception ex) when (ex is UnauthorizedAccessException or System.Security.SecurityException or IOException)
        {
            return false;
        }
    }

    private static bool CheckIsAdmin()
    {
        if (!OperatingSystem.IsWindows()) return false;
        try
        {
            using var identity = WindowsIdentity.GetCurrent();
            var principal = new WindowsPrincipal(identity);
            return principal.IsInRole(WindowsBuiltInRole.Administrator);
        }
        catch
        {
            return false;
        }
    }

    private static IEnumerable<ISensor> GetAllSensorsRecursive(IHardware hw, UpdateVisitor visitor)
    {
        if (visitor.HasCurrentReadings(hw))
        {
            foreach (var sensor in hw.Sensors)
                yield return sensor;
        }
        foreach (var sub in hw.SubHardware)
        {
            foreach (var s in GetAllSensorsRecursive(sub, visitor))
            {
                yield return s;
            }
        }
    }

    private static bool IsValidTemp(float? val) =>
        val.HasValue && float.IsFinite(val.Value) && val.Value > 0f && val.Value < 130f;

    private static bool IsValidPositive(float? val) =>
        val.HasValue && float.IsFinite(val.Value) && val.Value >= 0f;

    private static GpuTelemetryDto MapGpuHardware(IHardware hw, UpdateVisitor visitor)
    {
        string vendor = hw.HardwareType switch
        {
            HardwareType.GpuNvidia => "NVIDIA",
            HardwareType.GpuAmd => "AMD",
            HardwareType.GpuIntel => "Intel",
            _ => ""
        };

        var gpu = new GpuTelemetryDto
        {
            Name = hw.Name,
            Vendor = vendor,
            TelemetrySource = vendor.Length > 0
                ? $"LibreHardwareMonitor ({vendor})"
                : "LibreHardwareMonitor"
        };

        float? coreLoad = null;
        float? d3d3dLoad = null;
        float? fallbackCoreLoad = null;
        float? vramLoadPct = null;
        float? videoDecodeLoad = null;
        float? videoEncodeLoad = null;
        float? videoEngineLoad = null;
        float? dedicatedUsedMb = null;
        float? d3dDedicatedUsedMb = null;
        float? powerPreferred = null;
        float? powerFallback = null;
        float? coreClockPreferred = null;

        var fanRpms = new Dictionary<string, (string DisplayName, float Rpm)>(StringComparer.OrdinalIgnoreCase);
        var fanControls = new Dictionary<string, float>(StringComparer.OrdinalIgnoreCase);

        foreach (var s in GetAllSensorsRecursive(hw, visitor))
        {
            string sName = s.Name ?? "";
            string sLower = sName.Trim().ToLowerInvariant();

            if (s.SensorType == SensorType.Temperature && IsValidTemp(s.Value))
            {
                float t = s.Value!.Value;
                // Check memory BEFORE junction/hotspot so "GPU Memory Junction" maps strictly to VRAM memory temp.
                if (sLower.Contains("memory") || sLower.Contains("vram") || sLower.Contains("mem"))
                {
                    gpu.MemoryTempC = t;
                }
                else if (sLower.Contains("hot spot") || sLower.Contains("hotspot") || sLower.Contains("junction"))
                {
                    gpu.HotspotTempC = t;
                }
                else if (sLower.Contains("core") || sLower.Contains("edge") || !gpu.CoreTempC.HasValue)
                {
                    gpu.CoreTempC = t;
                }
            }
            else if (s.SensorType == SensorType.Clock && IsValidPositive(s.Value))
            {
                float mhz = s.Value!.Value;
                if (sLower.Contains("memory") || sLower.Contains("vram"))
                {
                    gpu.MemoryClockMhz = mhz;
                }
                else if (sLower == "gpu core" || sLower.Contains("graphics") || sLower.Contains("shader"))
                {
                    coreClockPreferred = mhz;
                }
                else if (sLower.Contains("core") && !coreClockPreferred.HasValue)
                {
                    coreClockPreferred = mhz;
                }
            }
            else if (s.SensorType == SensorType.Fan && IsValidPositive(s.Value))
            {
                float rpm = s.Value!.Value;
                fanRpms[sLower] = (sName.Trim(), rpm);
                if (!gpu.FanRpm.HasValue || rpm > gpu.FanRpm.Value)
                {
                    gpu.FanRpm = rpm;
                }
            }
            else if (s.SensorType == SensorType.Control && IsValidPositive(s.Value))
            {
                float pct = s.Value!.Value;
                fanControls[sLower] = pct;
                if (sLower.Contains("fan") && (!gpu.FanPercent.HasValue || pct > gpu.FanPercent.Value))
                {
                    gpu.FanPercent = pct;
                }
            }
            else if (s.SensorType == SensorType.Power && IsValidPositive(s.Value))
            {
                float watts = s.Value!.Value;
                if (sLower.Contains("package") || sLower.Contains("total board") || sLower == "gpu power" || sLower.Contains("ppt"))
                {
                    powerPreferred = watts;
                }
                else if (!powerFallback.HasValue)
                {
                    powerFallback = watts;
                }
            }
            else if (s.SensorType == SensorType.Load && IsValidPositive(s.Value))
            {
                float val = s.Value!.Value;
                if (sLower == "gpu core")
                {
                    coreLoad = val;
                }
                else if (sLower == "d3d 3d" || sLower == "3d")
                {
                    d3d3dLoad = val;
                }
                else if (sLower.Contains("memory controller"))
                {
                    gpu.MemoryControllerLoadPercent = val;
                }
                else if (sLower.Contains("video engine"))
                {
                    videoEngineLoad = val;
                }
                else if (sLower.Contains("d3d video decode"))
                {
                    videoDecodeLoad = val;
                }
                else if (sLower.Contains("d3d video encode"))
                {
                    videoEncodeLoad = val;
                }
                else if (sLower == "gpu board power" || sLower == "gpu power")
                {
                    gpu.PowerLimitPercent = val;
                }
                else if (sLower == "gpu memory" || sLower == "d3d dedicated memory usage")
                {
                    vramLoadPct = val;
                }
                else if ((sLower.Contains("core") || sLower == "gpu") && !fallbackCoreLoad.HasValue)
                {
                    fallbackCoreLoad = val;
                }
            }
            else if ((s.SensorType == SensorType.SmallData || s.SensorType == SensorType.Data) && IsValidPositive(s.Value))
            {
                float mb = s.SensorType == SensorType.Data ? s.Value!.Value * 1024f : s.Value!.Value;
                if (sLower == "gpu memory total")
                {
                    gpu.VramTotalMb = mb;
                }
                else if (sLower == "gpu memory used")
                {
                    dedicatedUsedMb = mb;
                }
                else if (sLower == "d3d dedicated memory used")
                {
                    d3dDedicatedUsedMb = mb;
                }
                else if (sLower == "d3d shared memory used")
                {
                    gpu.D3dSharedMb = mb;
                }
            }
            else if (s.SensorType == SensorType.Voltage && IsValidPositive(s.Value))
            {
                if (s.Value!.Value > 0.05f && (!gpu.VoltageV.HasValue || sLower.Contains("core")))
                {
                    gpu.VoltageV = s.Value.Value;
                }
            }
            else if (s.SensorType == SensorType.Throughput && IsValidPositive(s.Value))
            {
                float mbps = s.Value!.Value / (1024f * 1024f);
                if (sLower.Contains("pcie rx"))
                {
                    gpu.PcieRxMbS = mbps;
                }
                else if (sLower.Contains("pcie tx"))
                {
                    gpu.PcieTxMbS = mbps;
                }
            }
        }

        gpu.CoreClockMhz = coreClockPreferred;
        gpu.PowerWatts = powerPreferred ?? powerFallback;
        gpu.LoadPercent = coreLoad ?? d3d3dLoad ?? fallbackCoreLoad;
        gpu.VideoEngineLoadPercent = videoEngineLoad ?? (
            videoDecodeLoad.HasValue || videoEncodeLoad.HasValue
                ? MathF.Max(videoDecodeLoad ?? 0f, videoEncodeLoad ?? 0f)
                : null
        );
        gpu.VramUsedMb = dedicatedUsedMb ?? d3dDedicatedUsedMb;
        gpu.VramUsedPercent = vramLoadPct ?? (
            gpu.VramTotalMb is > 0f && gpu.VramUsedMb is >= 0f
                ? Math.Clamp((gpu.VramUsedMb.Value / gpu.VramTotalMb.Value) * 100f, 0f, 100f)
                : null
        );

        foreach (var kv in fanRpms)
        {
            float? ctrlPct = fanControls.TryGetValue(kv.Key, out float matchedPct)
                ? matchedPct
                : gpu.FanPercent;
            gpu.Fans.Add(new FanSensorDto
            {
                Name = kv.Value.DisplayName,
                Rpm = kv.Value.Rpm,
                Percent = ctrlPct
            });
        }

        return gpu;
    }

    public static int Main()
    {
        // LibreHardwareMonitor can share driver state across processes. Keep one
        // owner per desktop session, including when AURORA restarts as admin.
        Mutex owner;
        try
        {
            owner = new Mutex(false, @"Local\AURORA.HardwareMonitor");
        }
        catch (UnauthorizedAccessException)
        {
            // A different integrity level may own the mutex during a handoff.
            return 75;
        }
        using var ownedHandle = owner;
        try
        {
            if (!owner.WaitOne(0))
                return 75;
        }
        catch (AbandonedMutexException)
        {
            // The previous process exited and Windows transferred ownership.
        }
        try
        {
            return Run();
        }
        finally
        {
            owner.ReleaseMutex();
        }
    }

    private static int Run()
    {
        Console.OutputEncoding = Encoding.UTF8;
        bool isAdmin = CheckIsAdmin();

        // Отслеживание закрытия родительского процесса через закрытие потока stdin или Ctrl+C
        Console.CancelKeyPress += (_, e) =>
        {
            e.Cancel = true;
            ExitEvent.Set();
        };

        _ = Task.Run(async () =>
        {
            try
            {
                while (!ExitEvent.IsSet && await Console.In.ReadLineAsync() is not null)
                {
                    // Если родительский процесс жив и держит пайп открытым — ждём
                }
            }
            catch
            {
                // Поток ввода закрыт
            }
            finally
            {
                ExitEvent.Set();
            }
        });

        var computer = new Computer();
        try
        {
            // Open the shared library first. Enabling a group constructs it
            // synchronously, so keep each failure local to that group.
            computer.Open();
        }
        catch (Exception ex)
        {
            ReportFailure("open", ex);
            return 70;
        }

        bool groupsAvailable = EnableGroup("cpu", () => computer.IsCpuEnabled = true);
        groupsAvailable &= EnableGroup("gpu", () => computer.IsGpuEnabled = true);
        groupsAvailable &= EnableGroup("motherboard", () => computer.IsMotherboardEnabled = true);
        groupsAvailable &= EnableGroup("memory", () => computer.IsMemoryEnabled = true);
        groupsAvailable &= EnableGroup("storage", () => computer.IsStorageEnabled = true);
        groupsAvailable &= EnableGroup("controller", () => computer.IsControllerEnabled = true);

        var cpuPackageUnavailable = CpuPackageUnavailableReason();
        var visitor = new UpdateVisitor();
        long sequence = 0;
        try
        {
            while (!ExitEvent.IsSet)
            {
                computer.Accept(visitor);
                var snapshot = BuildSnapshot(computer, isAdmin, visitor, ++sequence);
                snapshot.Partial |= !groupsAvailable;
                if (snapshot.Cpu.PackageTempC is null)
                    snapshot.Cpu.PackageTempUnavailable = cpuPackageUnavailable;
                Console.WriteLine(JsonSerializer.Serialize(snapshot));
                Console.Out.Flush();
                if (ExitEvent.Wait(1000))
                    break;
            }
            return 0;
        }
        catch (Exception ex) when (ex is IOException or ObjectDisposedException)
        {
            return 0; // The parent closed the pipe.
        }
        catch (Exception ex)
        {
            ReportFailure("sample", ex);
            return 71;
        }
        finally
        {
            try
            {
                computer.Close();
            }
            catch (Exception ex)
            {
                ReportFailure("close", ex);
            }
        }
    }

    private static bool EnableGroup(string group, Action enable)
    {
        try
        {
            enable();
            return true;
        }
        catch (Exception ex)
        {
            ReportFailure(group, ex);
            return false;
        }
    }

    private static void ReportFailure(string stage, Exception ex)
    {
        try
        {
            // The parent accepts the stage and numeric status only.
            Console.Error.WriteLine($"hwmon:{stage}:{ex.HResult:X8}");
        }
        catch (Exception pipeError) when (pipeError is IOException or ObjectDisposedException)
        {
        }
    }

    private static HardwareTelemetryDto BuildSnapshot(Computer computer, bool isAdmin, UpdateVisitor visitor, long sequence)
    {
        var dto = new HardwareTelemetryDto
        {
            IsAdmin = isAdmin,
            SidecarOnline = true,
            SampleSequence = sequence,
            Partial = visitor.Partial,
            TimestampMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds()
        };

        bool cpuSelected = false;
        foreach (var hw in computer.Hardware)
        {
            switch (hw.HardwareType)
            {
                case HardwareType.Cpu:
                {
                    if (cpuSelected) break;
                    cpuSelected = true;
                    dto.Cpu.Name = hw.Name;
                    var clockValues = new List<float>();

                    foreach (var s in GetAllSensorsRecursive(hw, visitor))
                    {
                        string sName = s.Name?.Trim() ?? "";
                        string sLower = sName.ToLowerInvariant();

                        if (s.SensorType == SensorType.Temperature && IsValidTemp(s.Value))
                        {
                            if (sLower.Contains("distance") || sLower.Contains("tjmax")) continue;

                            float t = s.Value!.Value;
                            if (ReferenceEquals(s.Hardware, hw) && (sLower is "cpu package" or "package"))
                            {
                                if (!dto.Cpu.PackageTempC.HasValue)
                                {
                                    dto.Cpu.PackageTempC = t;
                                    dto.Cpu.PackageTempSensor = sName;
                                }
                            }
                            else
                            {
                                dto.Cpu.CoreTemps.Add(new CoreTempDto
                                {
                                    Name = sName,
                                    TempC = t
                                });
                                if ((sLower.StartsWith("cpu core #") || sLower.StartsWith("core #"))
                                    && (!dto.Cpu.MaxCoreTempC.HasValue || t > dto.Cpu.MaxCoreTempC.Value))
                                {
                                    dto.Cpu.MaxCoreTempC = t;
                                }
                            }
                        }
                        else if (s.SensorType == SensorType.Clock && IsValidPositive(s.Value))
                        {
                            if (!sLower.Contains("bus") && s.Value!.Value > 100f)
                            {
                                clockValues.Add(s.Value.Value);
                            }
                        }
                        else if (s.SensorType == SensorType.Power && IsValidPositive(s.Value))
                        {
                            if (sLower.Contains("package") || sLower.Contains("total") || !dto.Cpu.PowerWatts.HasValue)
                            {
                                dto.Cpu.PowerWatts = s.Value!.Value;
                            }
                        }
                        else if (s.SensorType == SensorType.Voltage && IsValidPositive(s.Value))
                        {
                            if ((sLower.Contains("core") || sLower.Contains("vid") || !dto.Cpu.VoltageV.HasValue) && s.Value!.Value > 0.2f && s.Value.Value < 2.5f)
                            {
                                dto.Cpu.VoltageV = s.Value.Value;
                            }
                        }
                    }

                    if (clockValues.Count > 0)
                    {
                        dto.Cpu.AvgClockMhz = clockValues.Average();
                    }
                    break;
                }

                case HardwareType.GpuNvidia:
                case HardwareType.GpuAmd:
                case HardwareType.GpuIntel:
                {
                    dto.Gpus.Add(MapGpuHardware(hw, visitor));
                    break;
                }

                case HardwareType.Motherboard:
                case HardwareType.SuperIO:
                case HardwareType.Cooler:
                case HardwareType.EmbeddedController:
                {
                    if (hw.HardwareType == HardwareType.Motherboard && !string.IsNullOrWhiteSpace(hw.Name))
                    {
                        dto.MotherboardName = hw.Name;
                    }

                    foreach (var s in GetAllSensorsRecursive(hw, visitor))
                    {
                        string sName = s.Name ?? "Датчик";
                        if (s.SensorType == SensorType.Fan && IsValidPositive(s.Value))
                        {
                            dto.SystemFans.Add(new FanSensorDto
                            {
                                Name = sName,
                                Rpm = s.Value!.Value
                            });
                        }
                        else if (s.SensorType == SensorType.Temperature && IsValidTemp(s.Value))
                        {
                            dto.MotherboardTemps.Add(new TempSensorDto
                            {
                                Name = sName,
                                TempC = s.Value!.Value
                            });
                        }
                    }
                    break;
                }

                case HardwareType.Storage:
                {
                    var st = new StorageTempDto
                    {
                        Name = hw.Name,
                        TemperatureSource = "LibreHardwareMonitor"
                    };
                    if (hw is StorageDevice disk)
                    {
                        st.DeviceId = checked((int)disk.Storage.DriveNumber);
                        st.TemperatureKind = disk.Storage.IsNVMe ? "nvme_composite" : "smart_current";
                    }

                    foreach (var s in GetAllSensorsRecursive(hw, visitor).Where(s => ReferenceEquals(s.Hardware, hw)))
                    {
                        string sLower = (s.Name ?? "").ToLowerInvariant();
                        if (s.SensorType == SensorType.Temperature && IsValidTemp(s.Value))
                        {
                            // In LibreHardwareMonitor 0.9.6 index 0 is the current SMART temperature.
                            // NVMe indices 10 and 11 are controller limits.
                            if (s.Index == 0 && st.TemperatureKind is not null)
                                st.TempC = s.Value!.Value;
                            else
                                st.TemperatureChannels.Add(new(s.Index, s.Name ?? $"Temperature #{s.Index}", s.Index switch
                                {
                                    10 when st.TemperatureKind == "nvme_composite" => "warning_limit",
                                    11 when st.TemperatureKind == "nvme_composite" => "critical_limit",
                                    _ => "sensor"
                                }, s.Value!.Value));
                        }
                        else if (s.SensorType == SensorType.Load && IsValidPositive(s.Value))
                        {
                            if (sLower.Contains("used"))
                            {
                                st.UsedPercent = s.Value!.Value;
                            }
                        }
                    }

                    dto.StorageTemps.Add(st);
                    break;
                }
            }
        }

        return dto;
    }
}
