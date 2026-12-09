"""MappingCharFilterFactory reads `mapping` whole when `new File(mapping)
.exists()` and split at commas otherwise. Absolute names only: GenVectors
runs in the pinned image but in /work, while the Sling process runs in
/opt/sling (see gen-image-fs/ for the relative names, checked directly)."""
from make_cases import analyzer

GL = "/usr/share/i18n/charmaps/ISO_8859-1,GL.gz"

NAMES = [
    GL, GL + "/", "//usr//share/i18n/charmaps/ISO_8859-1,GL.gz", "/lib/../share/i18n/charmaps/ISO_8859-1,GL.gz",
    "/bin/../../usr/share/i18n/charmaps/ISO_8859-1,GL.gz", "/usr/share/i18n/charmaps/./ISO_8859-1,GL.gz",
    GL + ",", GL + " ", " " + GL, GL + "/.", GL[:-1], "/usr/share/i18n/charmaps/ISO_8859-1\\,GL.gz",
    "/etc/passwd,/etc/hosts", "/etc/passwd,", "/root/a,b", "/tmp/a,b", "m.txt,n.txt",
]


def family_mapping_image_files():
    cases = []
    for index, name in enumerate(NAMES):
        files = {"m.txt": '"a" => "b"\n', "n.txt": '"c" => "d"\n'}
        case = analyzer("mapping-file-%d" % index, "keyword",
                        char_filters=[("Mapping", {"mapping": name}, files)], inputs=["abc"])
        # /tmp is the container's to fill, not the image's: refused.
        cases.append(case.unsupported() if name.startswith("/tmp/") else case)
    return cases


FAMILIES = {"mapping-image-files": family_mapping_image_files}
