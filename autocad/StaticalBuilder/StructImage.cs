using System;
using System.Text.Json;
using Autodesk.AutoCAD.DatabaseServices;
using Autodesk.AutoCAD.Geometry;

namespace StaticalBuilder;

internal static class StructImage
{
    internal static void WriteXData(Utf8JsonWriter writer, ResultBuffer data, string handle)
    {
        writer.WriteStartArray("xdata");
        foreach (TypedValue value in data.AsArray())
        {
            if (value.TypeCode == 1001)
            {
                continue;
            }
            writer.WriteStartArray();
            writer.WriteNumberValue(value.TypeCode);
            switch (value.TypeCode)
            {
                case 1000:
                case 1002:
                case 1003:
                    writer.WriteStringValue((string)value.Value);
                    break;
                case 1004:
                    writer.WriteStringValue(BitConverter.ToString((byte[])value.Value).Replace("-", string.Empty));
                    break;
                case 1005:
                    writer.WriteStringValue(value.Value is Handle link ? link.ToString()
                        : new Handle(Convert.ToInt64((string)value.Value, 16)).ToString());
                    break;
                case 1010:
                case 1011:
                case 1012:
                case 1013:
                    if (value.Value is Point3d point)
                    {
                        WriteNumbers(writer, point.X, point.Y, point.Z);
                    }
                    else
                    {
                        var vector = (Vector3d)value.Value;
                        WriteNumbers(writer, vector.X, vector.Y, vector.Z);
                    }
                    break;
                case 1040:
                case 1041:
                case 1042:
                    writer.WriteNumberValue((double)value.Value);
                    break;
                case 1070:
                    writer.WriteNumberValue((short)value.Value);
                    break;
                case 1071:
                    writer.WriteNumberValue((int)value.Value);
                    break;
                default:
                    throw new InvalidOperationException($"bad before-image for {handle}");
            }
            writer.WriteEndArray();
        }
        writer.WriteEndArray();
    }

    private static void WriteNumbers(Utf8JsonWriter writer, params double[] numbers)
    {
        writer.WriteStartArray();
        foreach (double number in numbers)
        {
            writer.WriteNumberValue(number);
        }
        writer.WriteEndArray();
    }
}
