"""Class files for ASM's dynamic constants and attribute cycles."""
import os, struct, sys

out = sys.argv[1]
os.makedirs(out, exist_ok=True)


def u1(v): return struct.pack('>B', v)
def u2(v): return struct.pack('>H', v & 0xFFFF)
def i4(v): return struct.pack('>i', v)
def utf(s): b = s.encode(); return u1(1) + u2(len(b)) + b


POOL = [
    utf('Foo'),                       # 1
    u1(7) + u2(1),                    # 2 Class Foo
    utf('java/lang/Object'),          # 3
    u1(7) + u2(3),                    # 4
    utf('Synthetic'),                 # 5
    utf('Deprecated'),                # 6
    utf('x'),                         # 7
    utf('I'),                         # 8
    utf('ConstantValue'),             # 9
    u1(3) + i4(42),                   # 10 Integer
    utf('Bar'),                       # 11
    utf('BootstrapMethods'),          # 12
    utf('bsm'),                       # 13
    utf('(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/Class;)I'),  # 14
    u1(12) + u2(13) + u2(14),         # 15 NameAndType
    u1(10) + u2(2) + u2(15),          # 16 Methodref Foo.bsm
    u1(15) + u1(6) + u2(16),          # 17 MethodHandle invokestatic
    utf('dyn'),                       # 18
    u1(12) + u2(18) + u2(8),          # 19 NameAndType dyn:I
    u1(17) + u2(0) + u2(19),          # 20 Dynamic bsm 0
    u1(8) + u2(7),                    # 21 String "x"
    u1(17) + u2(1) + u2(19),          # 22 Dynamic bsm 1 (args: #20 twice)
    u1(17) + u2(2) + u2(19),          # 23 Dynamic bsm 2 (args: itself)
    utf('y'),                         # 24
    u1(8) + u2(0),                    # 25 String with no utf8: null
    u1(17) + u2(3) + u2(19),          # 26 Dynamic bsm 3 (handle: the null string)
    u1(17) + u2(4) + u2(19),          # 27 Dynamic bsm 4 (handle: an Integer)
    u1(4) + struct.pack('>f', 1.5),   # 28 Float
    u1(7) + u2(3),                    # 29 Class java/lang/Object
    u1(16) + u2(8),                   # 30 MethodType "I"
    u1(17) + u2(5) + u2(19),          # 31 Dynamic bsm 5 (no arguments)
    u1(17) + u2(9) + u2(19),          # 32 Dynamic bsm 9 (out of range)
]


def bootstrap():
    methods = [
        (17, [10, 21, 25, 28, 29, 30, 17]),
        (17, [20, 20, 31]),
        (17, [23]),
        (25, [10]),
        (10, [10]),
        (17, []),
    ]
    body = u2(len(methods))
    for handle, args in methods:
        body += u2(handle) + u2(len(args)) + b''.join(u2(a) for a in args)
    return u2(12) + i4(len(body)) + body


def field(name, attrs):
    return u2(0x0009) + u2(name) + u2(8) + u2(len(attrs)) + b''.join(attrs)


def constant_value(index):
    return u2(9) + i4(2) + u2(index)


def classfile(fields, class_attrs=None, extra_tail=b''):
    pool = b''.join(POOL)
    body = u2(0x0021) + u2(2) + u2(4) + u2(0)
    body += u2(len(fields)) + b''.join(fields)
    body += u2(0)  # methods
    attrs = [bootstrap()] + (class_attrs or [])
    body += u2(len(attrs)) + b''.join(attrs)
    return b'\xca\xfe\xba\xbe' + u2(0) + u2(55) + u2(len(POOL) + 1) + pool + body + extra_tail


cases = {}
for name, index in [('d20', 20), ('d22', 22), ('d23', 23), ('d26', 26), ('d27', 27), ('d31', 31),
                    ('d32', 32), ('d10', 10), ('d25', 25)]:
    cases[name] = classfile([field(7, [constant_value(index)])])


def cycled_class(count, unknown_length):
    """Class attributes: [Bar unknown_length][Deprecated back to Bar], `count` times."""
    bar = u2(11) + i4(unknown_length) + b'\0' * unknown_length
    back = u2(6) + i4(-(len(bar) + 6))
    pool = b''.join(POOL)
    body = u2(0x0021) + u2(2) + u2(4) + u2(0) + u2(0) + u2(0)
    body += u2(count) + bootstrap() + bar + back
    # `count` counts the bootstrap attribute too.
    return b'\xca\xfe\xba\xbe' + u2(0) + u2(55) + u2(len(POOL) + 1) + pool + body


cases['k1'] = cycled_class(65535, 100)
cases['k2'] = cycled_class(65534, 100)
cases['k3'] = cycled_class(3, 100)


def cycled_field(count):
    """A field whose attributes cycle [Synthetic 8 (gap)][Deprecated back]: an even count
    ends on the Synthetic attribute, read as a phantom second field (access 5, name null,
    descriptor "I", no attributes) followed by no methods and no class attributes."""
    gap = u2(0) + u2(0) + u2(0) + u2(0)
    synthetic = u2(5) + i4(len(gap)) + gap
    back = u2(6) + i4(-(len(synthetic) + 6))
    plain = POOL[:19]  # no dynamic constant, so no BootstrapMethods needed
    pool = b''.join(plain)
    body = u2(0x0021) + u2(2) + u2(4) + u2(0)
    body += u2(2)  # fields: the cycled one and the phantom
    body += u2(0x0001) + u2(7) + u2(8) + u2(count) + synthetic + back
    return b'\xca\xfe\xba\xbe' + u2(0) + u2(55) + u2(len(plain) + 1) + pool + body


cases['f1'] = cycled_field(65534)
cases['f2'] = cycled_field(65535)
cases['f3'] = cycled_field(2)

for name, data in cases.items():
    with open(os.path.join(out, name + '.class'), 'wb') as f:
        f.write(data)
