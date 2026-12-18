using System.Text.Json;

namespace WinFall.WindowsShell;

public readonly record struct CompanionPoint(double X, double Y);
public readonly record struct CompanionRect(double X, double Y, double Width, double Height)
{
    public bool Intersects(CompanionRect other) =>
        X < other.X + other.Width && X + Width > other.X
        && Y < other.Y + other.Height && Y + Height > other.Y;
}

/// <summary>A validated, non-acting companion mark in physical desktop pixels.</summary>
public sealed record CompanionMark(
    string Kind, string Shape, string? Id, CompanionRect? Rect,
    IReadOnlyList<CompanionPoint> Points, string? Label, string? Color,
    double Width, bool Keep, TimeSpan Life, IReadOnlyList<CompanionRect> Clip)
{
    private static readonly HashSet<string> Shapes = [
        "box", "highlight", "circle", "ellipse", "line", "arrow", "stroke",
        "step", "label", "card", "text", "pen", "marker", "answer"
    ];
    private static readonly HashSet<string> Kinds = [
        "point", "draw", "clear", "erase", "safety-preview", "safety-clear"
    ];

    public static bool TryParse(JsonElement element, out CompanionMark? mark)
    {
        mark = null;
        if (element.ValueKind != JsonValueKind.Object || ReadString(element, "kind") is not { } kind
            || !Kinds.Contains(kind)) return false;
        var shape = ReadString(element, "shape") ?? (kind is "point" or "safety-preview" ? "circle" : "");
        if (kind == "draw" && !Shapes.Contains(shape)) return false;
        var id = ReadString(element, "id");
        if (id is { Length: > 128 } || id?.Any(char.IsControl) == true) return false;
        CompanionRect? rect = null;
        if (element.TryGetProperty("rect", out var rectValue) && rectValue.ValueKind != JsonValueKind.Null)
        {
            if (!ReadNumbers(rectValue, 4, out var numbers)
                || numbers[2] < 0 || numbers[3] < 0
                || numbers[2] > 100_000 || numbers[3] > 100_000)
                return false;
            rect = new(numbers[0], numbers[1], numbers[2], numbers[3]);
        }
        var points = new List<CompanionPoint>();
        if (element.TryGetProperty("points", out var pointsValue) && pointsValue.ValueKind != JsonValueKind.Null)
        {
            if (pointsValue.ValueKind != JsonValueKind.Array || pointsValue.GetArrayLength() > 64)
                return false;
            foreach (var point in pointsValue.EnumerateArray())
            {
                if (!ReadNumbers(point, 2, out var numbers)) return false;
                points.Add(new(numbers[0], numbers[1]));
            }
        }
        if (kind is "draw" or "point" or "safety-preview"
            && rect is null && points.Count == 0 && shape != "answer") return false;
        if (kind == "erase" && id is null && rect is null) return false;
        var label = ReadString(element, "label");
        if (label is { Length: > 4000 }) label = label[..4000];
        var width = ReadNumber(element, "width") ?? 3;
        var ttl = ReadNumber(element, "ttl_ms") ?? 6000;
        var keep = kind == "draw" && element.TryGetProperty("keep", out var keepValue) && keepValue.ValueKind == JsonValueKind.True;
        var clip = new List<CompanionRect>();
        if (element.TryGetProperty("clip", out var clipValue) && clipValue.ValueKind != JsonValueKind.Null)
        {
            if (clipValue.ValueKind != JsonValueKind.Array || clipValue.GetArrayLength() > 64)
                return false;
            if (ReadNumbers(clipValue, 4, out var single))
            {
                if (!AddClip(single, clip)) return false;
            }
            else
                foreach (var region in clipValue.EnumerateArray())
                {
                    if (!ReadNumbers(region, 4, out var numbers) || !AddClip(numbers, clip))
                        return false;
                }
        }
        mark = new(kind, shape, id, rect, points, label, ReadString(element, "color"),
            Math.Clamp(width, 1, 24), keep, TimeSpan.FromMilliseconds(Math.Clamp(ttl, 100, 300_000)), clip);
        return true;
    }

    private static bool AddClip(double[] numbers, List<CompanionRect> clip)
    {
        if (numbers[2] <= 0 || numbers[3] <= 0 || numbers[2] > 100_000 || numbers[3] > 100_000)
            return false;
        clip.Add(new(numbers[0], numbers[1], numbers[2], numbers[3]));
        return true;
    }

    private static string? ReadString(JsonElement element, string name) =>
        element.TryGetProperty(name, out var value) && value.ValueKind == JsonValueKind.String
            ? value.GetString() : null;

    private static double? ReadNumber(JsonElement element, string name) =>
        element.TryGetProperty(name, out var value) && value.ValueKind == JsonValueKind.Number
            && value.TryGetDouble(out var number) && double.IsFinite(number) ? number : null;

    private static bool ReadNumbers(JsonElement array, int count, out double[] numbers)
    {
        numbers = [];
        if (array.ValueKind != JsonValueKind.Array || array.GetArrayLength() != count) return false;
        var result = new double[count];
        var index = 0;
        foreach (var value in array.EnumerateArray())
        {
            if (value.ValueKind != JsonValueKind.Number || !value.TryGetDouble(out var number)
                || !double.IsFinite(number) || Math.Abs(number) > 1_000_000)
                return false;
            result[index++] = number;
        }
        numbers = result;
        return true;
    }
}

public sealed class CompanionMarkStore
{
    public const int MaximumMarks = 24;
    public const int MaximumKept = 8;
    private readonly List<(CompanionMark Mark, DateTimeOffset Expires)> _marks = [];
    public IReadOnlyList<CompanionMark> Marks => _marks.Select(entry => entry.Mark).ToArray();

    public void Apply(CompanionMark mark, DateTimeOffset now)
    {
        Expire(now);
        if (mark.Kind == "clear")
        {
            _marks.Clear();
            return;
        }
        if (mark.Kind == "safety-clear")
        {
            _marks.RemoveAll(entry => entry.Mark.Kind == "safety-preview");
            return;
        }
        if (mark.Kind == "erase")
        {
            _marks.RemoveAll(entry => mark.Id is not null && entry.Mark.Id == mark.Id
                || mark.Rect is { } region && entry.Mark.Rect is { } existing && region.Intersects(existing));
            return;
        }
        if (mark.Kind is "point" or "safety-preview")
            _marks.RemoveAll(entry => entry.Mark.Kind == mark.Kind);
        if (mark.Id is not null)
            _marks.RemoveAll(entry => entry.Mark.Id == mark.Id);
        if (mark.Keep && _marks.Count(entry => entry.Mark.Keep) >= MaximumKept)
            return;
        if (_marks.Count == MaximumMarks)
            _marks.RemoveAt(_marks.FindIndex(entry => !entry.Mark.Keep));
        _marks.Add((mark, now + mark.Life));
    }

    public bool Expire(DateTimeOffset now) =>
        _marks.RemoveAll(entry => !entry.Mark.Keep && entry.Expires <= now) != 0;

    public void Clear() => _marks.Clear();
}
