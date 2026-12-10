<%@page session="false" import="javax.jcr.*,javax.jcr.security.*,javax.jcr.version.*,java.util.*,java.io.*,java.security.Principal,org.apache.jackrabbit.api.*,org.apache.jackrabbit.api.security.*,org.apache.jackrabbit.api.security.authorization.*,org.apache.jackrabbit.api.security.user.*"%><%@taglib prefix="sling" uri="http://sling.apache.org/taglibs/sling/1.0"%><sling:defineObjects/><%!
/*
 * The content_edit phase's edit probe (crates/froe-cli/tests/interop/edit_probe.rs).
 *
 * `batch`: one JCR call per line, `op` then base64 fields, run in order on
 * one session and saved at the end. Every outcome is printed as a line, and
 * a failure as `refused\t<exception>` after `s.refresh(false)`, so a batch
 * Oak refuses is told apart from a probe that broke.
 * `read`: `path\tproperty` lines (base64), answered from the NodeStore so
 * hidden items are readable too.
 * `versions`: versionable paths, answered with what the version API says.
 * `environment`: the JVM facts froe's specifications assume.
 */
static final Base64.Decoder D = Base64.getDecoder();
static final Base64.Encoder E = Base64.getEncoder();

static String text(String field) throws Exception { return new String(D.decode(field), "UTF-8"); }
static String b64(String text) throws Exception { return E.encodeToString(text.getBytes("UTF-8")); }

static String[] split(String text, String separator) {
    if (text.isEmpty()) return new String[0];
    return text.split(separator, -1);
}

static Principal principal(Session s, final String name) throws Exception {
    Principal known = ((JackrabbitSession) s).getPrincipalManager().getPrincipal(name);
    if (known != null) return known;
    return new Principal() { public String getName() { return name; } };
}

static Privilege[] privileges(AccessControlManager acm, String names) throws Exception {
    String[] list = split(names, ",");
    Privilege[] privileges = new Privilege[list.length];
    for (int i = 0; i < list.length; i++) privileges[i] = acm.privilegeFromName(list[i]);
    return privileges;
}

/* A restriction field: restrictions joined by U+001E, each name, type,
   multiple flag and values joined by U+001D. Single values go in `single`,
   arrays in `multiple`. */
static void restrictions(ValueFactory vf, String field, Map<String, Value> single, Map<String, Value[]> multiple) throws Exception {
    for (String restriction : split(field, "\u001e")) {
        String[] parts = restriction.split("\u001d", -1);
        int type = Integer.parseInt(parts[1]);
        Value[] values = new Value[parts.length - 3];
        for (int i = 3; i < parts.length; i++) values[i - 3] = vf.createValue(parts[i], type);
        if (parts[2].equals("1")) multiple.put(parts[0], values); else single.put(parts[0], values[0]);
    }
}

static Set<String> leaves(Privilege[] privileges) {
    Set<String> names = new TreeSet<String>();
    for (Privilege privilege : privileges) {
        if (privilege.isAggregate()) {
            for (Privilege leaf : privilege.getAggregatePrivileges()) if (!leaf.isAggregate()) names.add(leaf.getName());
        } else {
            names.add(privilege.getName());
        }
    }
    return names;
}

static Map<String, List<String>> restrictionText(JackrabbitAccessControlEntry entry) throws Exception {
    Map<String, List<String>> out = new TreeMap<String, List<String>>();
    for (String name : entry.getRestrictionNames()) {
        List<String> values = new ArrayList<String>();
        Value[] all = entry.getRestrictions(name);
        if (all != null) for (Value v : all) values.add(v.getString());
        out.put(name, values);
    }
    return out;
}

static Map<String, List<String>> restrictionText(Map<String, Value> single, Map<String, Value[]> multiple) throws Exception {
    Map<String, List<String>> out = new TreeMap<String, List<String>>();
    for (Map.Entry<String, Value> e : single.entrySet()) out.put(e.getKey(), Collections.singletonList(e.getValue().getString()));
    for (Map.Entry<String, Value[]> e : multiple.entrySet()) {
        List<String> values = new ArrayList<String>();
        for (Value v : e.getValue()) values.add(v.getString());
        out.put(e.getKey(), values);
    }
    return out;
}

/* An entry field: principal, allow flag, privileges (comma) and
   restrictions, joined by U+001F. */
static JackrabbitAccessControlEntry find(Session s, JackrabbitAccessControlList acl, String field) throws Exception {
    String[] parts = field.split("\u001f", -1);
    AccessControlManager acm = s.getAccessControlManager();
    Set<String> wanted = leaves(privileges(acm, parts[2]));
    Map<String, Value> single = new HashMap<String, Value>();
    Map<String, Value[]> multiple = new HashMap<String, Value[]>();
    restrictions(s.getValueFactory(), parts[3], single, multiple);
    Map<String, List<String>> wantedRestrictions = restrictionText(single, multiple);
    for (AccessControlEntry candidate : acl.getAccessControlEntries()) {
        JackrabbitAccessControlEntry entry = (JackrabbitAccessControlEntry) candidate;
        if (entry.getPrincipal().getName().equals(parts[0])
                && entry.isAllow() == parts[1].equals("1")
                && leaves(entry.getPrivileges()).equals(wanted)
                && restrictionText(entry).equals(wantedRestrictions)) {
            return entry;
        }
    }
    throw new AccessControlException("no entry equal to " + field.replace('\u001f', '|'));
}

static void addEntry(Session s, JackrabbitAccessControlList acl, String field) throws Exception {
    String[] parts = field.split("\u001f", -1);
    Map<String, Value> single = new HashMap<String, Value>();
    Map<String, Value[]> multiple = new HashMap<String, Value[]>();
    restrictions(s.getValueFactory(), parts[3], single, multiple);
    acl.addEntry(principal(s, parts[0]), privileges(s.getAccessControlManager(), parts[2]), parts[1].equals("1"), single, multiple);
}

/* P(path): the node's ACL, or the one it may have; "" is the repository. */
static JackrabbitAccessControlList acl(AccessControlManager acm, String path, boolean existing) throws Exception {
    String at = path.isEmpty() ? null : path;
    for (AccessControlPolicy policy : acm.getPolicies(at)) {
        if (policy instanceof JackrabbitAccessControlList) return (JackrabbitAccessControlList) policy;
    }
    if (!existing) {
        AccessControlPolicyIterator applicable = acm.getApplicablePolicies(at);
        while (applicable.hasNext()) {
            AccessControlPolicy policy = applicable.nextAccessControlPolicy();
            if (policy instanceof JackrabbitAccessControlList) return (JackrabbitAccessControlList) policy;
        }
    }
    throw new AccessControlException("no access control list at " + path);
}

/* Q(principal). */
static PrincipalAccessControlList principalAcl(Session s, String name, boolean existing) throws Exception {
    JackrabbitAccessControlManager acm = (JackrabbitAccessControlManager) s.getAccessControlManager();
    Principal p = principal(s, name);
    for (JackrabbitAccessControlPolicy policy : acm.getPolicies(p)) {
        if (policy instanceof PrincipalAccessControlList) return (PrincipalAccessControlList) policy;
    }
    if (!existing) {
        for (JackrabbitAccessControlPolicy policy : acm.getApplicablePolicies(p)) {
            if (policy instanceof PrincipalAccessControlList) return (PrincipalAccessControlList) policy;
        }
    }
    throw new AccessControlException("no principal policy for " + name);
}

/* A principal entry field: effective path ("" for null, marked by a
   leading U+0000), privileges, restrictions, joined by U+001F. */
static String effectivePath(String field) { return field.equals("\u0000") ? null : field; }

static PrincipalAccessControlList.Entry findPrincipal(Session s, PrincipalAccessControlList pacl, String field) throws Exception {
    String[] parts = field.split("\u001f", -1);
    String path = effectivePath(parts[0]);
    Set<String> wanted = leaves(privileges(s.getAccessControlManager(), parts[1]));
    Map<String, Value> single = new HashMap<String, Value>();
    Map<String, Value[]> multiple = new HashMap<String, Value[]>();
    restrictions(s.getValueFactory(), parts[2], single, multiple);
    Map<String, List<String>> wantedRestrictions = restrictionText(single, multiple);
    for (AccessControlEntry candidate : pacl.getAccessControlEntries()) {
        PrincipalAccessControlList.Entry entry = (PrincipalAccessControlList.Entry) candidate;
        String effective = entry.getEffectivePath();
        if ((effective == null ? path == null : effective.equals(path))
                && leaves(entry.getPrivileges()).equals(wanted)
                && restrictionText(entry).equals(wantedRestrictions)) {
            return entry;
        }
    }
    throw new AccessControlException("no principal entry equal to " + field.replace('\u001f', '|'));
}

static void addPrincipalEntry(Session s, PrincipalAccessControlList pacl, String field) throws Exception {
    String[] parts = field.split("\u001f", -1);
    Map<String, Value> single = new HashMap<String, Value>();
    Map<String, Value[]> multiple = new HashMap<String, Value[]>();
    restrictions(s.getValueFactory(), parts[2], single, multiple);
    pacl.addEntry(effectivePath(parts[0]), privileges(s.getAccessControlManager(), parts[1]), single, multiple);
}

static Value[] values(ValueFactory vf, String[] a, int from, int type) throws Exception {
    Value[] vs = new Value[a.length - from];
    for (int i = from; i < a.length; i++) {
        vs[i - from] = type == PropertyType.BINARY
            ? vf.createValue(vf.createBinary(new ByteArrayInputStream(D.decode(a[i]))))
            : vf.createValue(a[i], type);
    }
    return vs;
}

static Authorizable authorizable(UserManager um, Map<String, Authorizable> created, String id) throws Exception {
    Authorizable known = created.get(id);
    if (known != null) return known;
    Authorizable found = um.getAuthorizable(id);
    if (found == null) throw new RepositoryException("no authorizable " + id);
    return found;
}

static String sorted(Collection<String> items) {
    List<String> list = new ArrayList<String>(items);
    Collections.sort(list);
    StringBuilder out = new StringBuilder();
    for (String item : list) { if (out.length() > 0) out.append(','); out.append(item); }
    return out.toString();
}

static org.apache.jackrabbit.oak.spi.state.NodeStore nodeStore(org.apache.sling.api.scripting.SlingScriptHelper sling) {
    return sling.getService(org.apache.jackrabbit.oak.spi.state.NodeStore.class);
}

static void run(Session s, org.apache.sling.api.scripting.SlingScriptHelper sling, String batch, JspWriter out) throws Exception {
    ValueFactory vf = s.getValueFactory();
    VersionManager vm = s.getWorkspace().getVersionManager();
    UserManager um = ((JackrabbitSession) s).getUserManager();
    Map<String, Authorizable> created = new LinkedHashMap<String, Authorizable>();
    /* Each creation's path, read while the object is connected: a root flush
       disconnects an object whose folder only its Java name found (an
       intermediate path cut inside a character), and getPath() then throws. */
    Map<String, String> createdPaths = new LinkedHashMap<String, String>();
    for (String line : batch.split("\n")) {
        if (line.isEmpty()) continue;
        String[] f = line.split("\t", -1);
        String[] a = new String[f.length];
        for (int i = 1; i < f.length; i++) a[i] = text(f[i]);
        String op = f[0];
        if (op.equals("save")) { s.save();
        } else if (op.equals("set")) {
            Node n = s.getNode(a[1]); int type = Integer.parseInt(a[3]);
            Value[] vs = values(vf, a, 5, type);
            if (a[4].equals("1")) n.setProperty(a[2], vs, type); else n.setProperty(a[2], vs[0]);
        } else if (op.equals("remove-property")) { s.getNode(a[1]).getProperty(a[2]).remove();
        } else if (op.equals("add-node")) {
            int slash = a[1].lastIndexOf('/');
            Node parent = s.getNode(slash == 0 ? "/" : a[1].substring(0, slash));
            if (a[2].isEmpty()) parent.addNode(a[1].substring(slash + 1));
            else parent.addNode(a[1].substring(slash + 1), a[2]);
        } else if (op.equals("add-mixin")) { s.getNode(a[1]).addMixin(a[2]);
        } else if (op.equals("remove-node")) { s.getNode(a[1]).remove();
        } else if (op.equals("move")) { s.move(a[1], a[2]);
        } else if (op.equals("copy")) { s.save(); s.getWorkspace().copy(a[1], a[2]);
        } else if (op.equals("rename")) { Node n = s.getNode(a[1]);
            n.getClass().getMethod("rename", String.class).invoke(n, a[2]);
        } else if (op.equals("order-before")) { Node n = s.getNode(a[1]);
            n.getParent().orderBefore(n.getName(), a[2].isEmpty() ? null : a[2]);
        } else if (op.equals("set-mixins")) { Node n = s.getNode(a[1]);
            String[] mixins = split(a[2], ",");
            n.getClass().getMethod("setMixins", String[].class).invoke(n, (Object) mixins);
        } else if (op.equals("set-primary-type")) { s.getNode(a[1]).setPrimaryType(a[2]);
        } else if (op.equals("lock")) { s.save();
            s.getWorkspace().getLockManager().lock(a[1], a[2].equals("1"), false, Long.MAX_VALUE, null);
        } else if (op.equals("unlock")) { s.save();
            javax.jcr.lock.LockManager locks = s.getWorkspace().getLockManager();
            locks.addLockToken(a[1]); locks.unlock(a[1]);
        } else if (op.equals("raw-add")) {
            /* A node without a primary type, as only the NodeStore can write one. */
            s.save();
            org.apache.jackrabbit.oak.spi.state.NodeStore store = nodeStore(sling);
            org.apache.jackrabbit.oak.spi.state.NodeBuilder root = store.getRoot().builder();
            org.apache.jackrabbit.oak.spi.state.NodeBuilder b = root;
            for (String segment : a[1].substring(1).split("/")) b = b.child(segment);
            store.merge(root, org.apache.jackrabbit.oak.spi.commit.EmptyHook.INSTANCE, org.apache.jackrabbit.oak.spi.commit.CommitInfo.EMPTY);
            s.refresh(true);
        } else if (op.equals("raw-set")) {
            /* A NAME property written past every editor: content no session could make. */
            s.save();
            org.apache.jackrabbit.oak.spi.state.NodeStore store = nodeStore(sling);
            org.apache.jackrabbit.oak.spi.state.NodeBuilder root = store.getRoot().builder();
            org.apache.jackrabbit.oak.spi.state.NodeBuilder b = root;
            for (String segment : a[1].substring(1).split("/")) b = b.getChildNode(segment);
            b.setProperty(a[2], a[3], org.apache.jackrabbit.oak.api.Type.NAME);
            store.merge(root, org.apache.jackrabbit.oak.spi.commit.EmptyHook.INSTANCE, org.apache.jackrabbit.oak.spi.commit.CommitInfo.EMPTY);
            s.refresh(true);
        } else if (op.equals("register-namespace")) { s.save();
            s.getWorkspace().getNamespaceRegistry().registerNamespace(a[1], a[2]);
        } else if (op.equals("unregister-namespace")) { s.save();
            s.getWorkspace().getNamespaceRegistry().unregisterNamespace(a[1]);
        } else if (op.equals("register-cnd")) { s.save();
            org.apache.jackrabbit.commons.cnd.CndImporter.registerNodeTypes(new StringReader(a[1]), s, a[2].equals("1"));
        } else if (op.equals("unregister-node-types")) { s.save();
            s.getWorkspace().getNodeTypeManager().unregisterNodeTypes(split(a[1], ","));
        } else if (op.equals("register-privilege")) { s.save();
            ((JackrabbitWorkspace) s.getWorkspace()).getPrivilegeManager().registerPrivilege(a[1], a[2].equals("1"), split(a[3], ","));
        } else if (op.equals("checkin")) { s.save(); vm.checkin(a[1]);
        } else if (op.equals("checkout")) { s.save(); vm.checkout(a[1]);
        } else if (op.equals("checkpoint")) { s.save(); vm.checkpoint(a[1]);
        } else if (op.equals("restore")) { s.save(); vm.restore(a[1], a[2], false);
        } else if (op.equals("add-version-label")) { s.save();
            vm.getVersionHistory(a[1]).addVersionLabel(a[2], a[3], a[4].equals("1"));
        } else if (op.equals("remove-version-label")) { s.save();
            vm.getVersionHistory(a[1]).removeVersionLabel(a[2]);
        } else if (op.equals("remove-version")) { s.save();
            vm.getVersionHistory(a[1]).removeVersion(a[2]);
        } else if (op.equals("add-ace")) {
            AccessControlManager acm = s.getAccessControlManager();
            JackrabbitAccessControlList acl = acl(acm, a[1], false);
            addEntry(s, acl, a[2]);
            acm.setPolicy(a[1].isEmpty() ? null : a[1], acl);
        } else if (op.equals("remove-ace")) {
            AccessControlManager acm = s.getAccessControlManager();
            JackrabbitAccessControlList acl = acl(acm, a[1], true);
            acl.removeAccessControlEntry(find(s, acl, a[2]));
            acm.setPolicy(a[1].isEmpty() ? null : a[1], acl);
        } else if (op.equals("order-ace")) {
            AccessControlManager acm = s.getAccessControlManager();
            JackrabbitAccessControlList acl = acl(acm, a[1], true);
            acl.orderBefore(find(s, acl, a[2]), a[3].isEmpty() ? null : find(s, acl, a[3]));
            acm.setPolicy(a[1].isEmpty() ? null : a[1], acl);
        } else if (op.equals("set-acl")) {
            AccessControlManager acm = s.getAccessControlManager();
            JackrabbitAccessControlList acl = acl(acm, a[1], false);
            for (AccessControlEntry entry : acl.getAccessControlEntries()) acl.removeAccessControlEntry(entry);
            for (String entry : split(a[2], "\u001b")) addEntry(s, acl, entry);
            acm.setPolicy(a[1].isEmpty() ? null : a[1], acl);
        } else if (op.equals("remove-acl")) {
            AccessControlManager acm = s.getAccessControlManager();
            acm.removePolicy(a[1].isEmpty() ? null : a[1], acl(acm, a[1], true));
        } else if (op.equals("add-principal-entry")) {
            PrincipalAccessControlList pacl = principalAcl(s, a[1], false);
            addPrincipalEntry(s, pacl, a[2]);
            s.getAccessControlManager().setPolicy(pacl.getPath(), pacl);
        } else if (op.equals("remove-principal-entry")) {
            PrincipalAccessControlList pacl = principalAcl(s, a[1], true);
            pacl.removeAccessControlEntry(findPrincipal(s, pacl, a[2]));
            s.getAccessControlManager().setPolicy(pacl.getPath(), pacl);
        } else if (op.equals("order-principal-entry")) {
            PrincipalAccessControlList pacl = principalAcl(s, a[1], true);
            pacl.orderBefore(findPrincipal(s, pacl, a[2]), a[3].isEmpty() ? null : findPrincipal(s, pacl, a[3]));
            s.getAccessControlManager().setPolicy(pacl.getPath(), pacl);
        } else if (op.equals("set-principal-policy")) {
            PrincipalAccessControlList pacl = principalAcl(s, a[1], false);
            for (AccessControlEntry entry : pacl.getAccessControlEntries()) pacl.removeAccessControlEntry(entry);
            for (String entry : split(a[2], "\u001b")) addPrincipalEntry(s, pacl, entry);
            s.getAccessControlManager().setPolicy(pacl.getPath(), pacl);
        } else if (op.equals("remove-principal-policy")) {
            PrincipalAccessControlList pacl = principalAcl(s, a[1], true);
            s.getAccessControlManager().removePolicy(pacl.getPath(), pacl);
        } else if (op.equals("create-user")) {
            final String name = a[3].isEmpty() ? a[1] : a[3];
            Principal p = new Principal() { public String getName() { return name; } };
            Authorizable made = um.createUser(a[1], a[2].isEmpty() ? null : a[2], p, a[4].isEmpty() ? null : a[4]);
            created.put(a[1], made); createdPaths.put(a[1], made.getPath());
        } else if (op.equals("create-system-user")) {
            Authorizable made = um.createSystemUser(a[1], a[2].isEmpty() ? null : a[2]);
            created.put(a[1], made); createdPaths.put(a[1], made.getPath());
        } else if (op.equals("create-group")) {
            final String name = a[2].isEmpty() ? a[1] : a[2];
            Principal p = new Principal() { public String getName() { return name; } };
            Authorizable made = um.createGroup(a[1], p, a[3].isEmpty() ? null : a[3]);
            created.put(a[1], made); createdPaths.put(a[1], made.getPath());
        } else if (op.equals("add-members")) {
            Group g = (Group) authorizable(um, created, a[1]);
            Set<String> failed = g.addMembers(split(a[2], "\u001f"));
            out.println("report\tmembers-not-added\t" + a[1] + "\t" + sorted(failed));
        } else if (op.equals("remove-members")) {
            Group g = (Group) authorizable(um, created, a[1]);
            Set<String> failed = g.removeMembers(split(a[2], "\u001f"));
            out.println("report\tmembers-not-removed\t" + a[1] + "\t" + sorted(failed));
        } else if (op.equals("set-password")) {
            ((User) authorizable(um, created, a[1])).changePassword(a[2]);
        } else if (op.equals("disable-user")) {
            ((User) authorizable(um, created, a[1])).disable(a[2].equals("\u0000") ? null : a[2]);
        } else if (op.equals("grant-impersonation")) {
            User u = (User) authorizable(um, created, a[1]);
            Authorizable named = created.get(a[2]);
            Principal p = named != null ? named.getPrincipal() : principal(s, a[2]);
            out.println("report\tgrant-impersonation\t" + a[1] + "\t" + u.getImpersonation().grantImpersonation(p));
        } else if (op.equals("revoke-impersonation")) {
            User u = (User) authorizable(um, created, a[1]);
            final String name = a[2];
            Principal p = new Principal() { public String getName() { return name; } };
            out.println("report\trevoke-impersonation\t" + a[1] + "\t" + u.getImpersonation().revokeImpersonation(p));
        } else if (op.equals("set-authorizable-property")) {
            Authorizable au = authorizable(um, created, a[1]); int type = Integer.parseInt(a[3]);
            Value[] vs = values(vf, a, 5, type);
            if (a[4].equals("1")) au.setProperty(a[2], vs); else au.setProperty(a[2], vs[0]);
        } else if (op.equals("remove-authorizable-property")) {
            out.println("report\tremove-authorizable-property\t" + a[1] + "\t" + authorizable(um, created, a[1]).removeProperty(a[2]));
        } else if (op.equals("remove-authorizable")) {
            authorizable(um, created, a[1]).remove();
            created.remove(a[1]); createdPaths.remove(a[1]);
        } else {
            throw new RepositoryException("unknown probe operation " + op);
        }
    }
    s.save();
    for (Map.Entry<String, Authorizable> entry : created.entrySet()) {
        String path;
        try {
            path = entry.getValue().getPath();
        } catch (IllegalStateException disconnected) {
            /* Oak's own outcome for such an object: its tree is gone from
               the session, the content saved where its creation put it. */
            path = createdPaths.get(entry.getKey());
        }
        out.println("created\t" + b64(entry.getKey()) + "\t" + b64(path));
    }
    out.println("saved");
}

static long newestCreated(org.apache.jackrabbit.oak.spi.state.NodeState node, long newest) {
    org.apache.jackrabbit.oak.api.PropertyState created = node.getProperty("jcr:created");
    if (created != null && created.getType() == org.apache.jackrabbit.oak.api.Type.LONG) {
        newest = Math.max(newest, created.getValue(org.apache.jackrabbit.oak.api.Type.LONG));
    }
    for (org.apache.jackrabbit.oak.spi.state.ChildNodeEntry child : node.getChildNodeEntries()) {
        newest = newestCreated(child.getNodeState(), newest);
    }
    return newest;
}

static void read(org.apache.sling.api.scripting.SlingScriptHelper sling, String request, JspWriter out) throws Exception {
    org.apache.jackrabbit.oak.spi.state.NodeState root = nodeStore(sling).getRoot();
    for (String line : request.split("\n")) {
        if (line.isEmpty()) continue;
        String[] f = line.split("\t", -1);
        org.apache.jackrabbit.oak.spi.state.NodeState node = root;
        for (String segment : text(f[0]).split("/")) if (!segment.isEmpty()) node = node.getChildNode(segment);
        /* froe names a hidden child's property relative to the node:
           ":status/lastUpdated". */
        String name = text(f[1]);
        int slash = name.lastIndexOf('/');
        if (slash > 0) {
            for (String segment : name.substring(0, slash).split("/")) node = node.getChildNode(segment);
            name = name.substring(slash + 1);
        }
        org.apache.jackrabbit.oak.api.PropertyState property = node.exists() ? node.getProperty(name) : null;
        /* froe records the hybrid unique strategy's update time at the
           definition; Oak's newest entry under :property-index holds it. */
        if (property == null && "jcr:created".equals(text(f[1])) && node.hasChildNode(":property-index")) {
            long newest = newestCreated(node.getChildNode(":property-index"), Long.MIN_VALUE);
            if (newest != Long.MIN_VALUE) { out.println("value\t" + b64(Long.toString(newest))); continue; }
        }
        if (property == null) { out.println("absent"); continue; }
        StringBuilder answer = new StringBuilder(property.isArray() ? "values" : "value");
        for (int i = 0; i < property.count(); i++) {
            answer.append('\t').append(b64(property.getValue(org.apache.jackrabbit.oak.api.Type.STRING, i)));
        }
        out.println(answer);
    }
}

static void versions(Session s, String request, JspWriter out) throws Exception {
    VersionManager vm = s.getWorkspace().getVersionManager();
    for (String path : request.split("\n")) {
        if (path.isEmpty()) continue;
        if (!s.nodeExists(path)) { out.println(path + " absent"); continue; }
        if (!s.getNode(path).isNodeType("mix:versionable")) { out.println(path + " not-versionable"); continue; }
        VersionHistory history = vm.getVersionHistory(path);
        List<String> names = new ArrayList<String>();
        VersionIterator all = history.getAllVersions();
        while (all.hasNext()) names.add(all.nextVersion().getName());
        List<String> labels = new ArrayList<String>(Arrays.asList(history.getVersionLabels()));
        Collections.sort(labels);
        Version base = vm.getBaseVersion(path);
        String found = s.getNodeByIdentifier(base.getIdentifier()).getPath();
        out.println(path + " versions=" + names + " base=" + base.getName() + " checkedOut="
            + vm.isCheckedOut(path) + " labels=" + labels + " baseByIdentifier=" + found.substring(found.lastIndexOf('/') + 1));
    }
}

static void environment(String probe, JspWriter out) throws Exception {
    out.println("java.version=" + System.getProperty("java.version"));
    out.println("locale=" + Locale.getDefault());
    out.println("timezone=" + TimeZone.getDefault().getID() + " offset=" + TimeZone.getDefault().getOffset(System.currentTimeMillis()));
    out.println("calendar=" + org.apache.jackrabbit.util.ISO8601.format(Calendar.getInstance()));
    out.println("lowercase=" + b64(probe.toLowerCase()));
    /* Java's HashMap iteration over the probe's names, as Oak's session builder keeps them. */
    HashMap<String, Boolean> order = new HashMap<String, Boolean>();
    for (String name : probe.split(",")) order.put(name, Boolean.TRUE);
    out.println("hashmap=" + b64(String.join(",", order.keySet())));
    org.osgi.framework.Bundle self = org.osgi.framework.FrameworkUtil.getBundle(Session.class);
    for (org.osgi.framework.Bundle bundle : self.getBundleContext().getBundles()) {
        if (!bundle.getSymbolicName().startsWith("org.apache.jackrabbit.oak-")) continue;
        Class<?> context;
        try {
            context = bundle.loadClass("org.apache.jackrabbit.oak.plugins.index.search.spi.editor.FulltextIndexEditorContext");
        } catch (ClassNotFoundException e) { continue; }
        out.println("tika-bundle=" + bundle.getSymbolicName() + " context-from=" + org.osgi.framework.FrameworkUtil.getBundle(context).getSymbolicName());
        ClassLoader previous = Thread.currentThread().getContextClassLoader();
        Thread.currentThread().setContextClassLoader(context.getClassLoader());
        try {
            Class<?> configClass = bundle.loadClass("org.apache.tika.config.TikaConfig");
            Object config = configClass.getConstructor(InputStream.class).newInstance(context.getResource("tika-config.xml").openStream());
            Class<?> parserClass = bundle.loadClass("org.apache.tika.parser.AutoDetectParser");
            Object parser = parserClass.getConstructor(configClass).newInstance(config);
            Class<?> contextClass = bundle.loadClass("org.apache.tika.parser.ParseContext");
            Object parseContext = contextClass.getConstructor().newInstance();
            Set<?> types = (Set<?>) parserClass.getMethod("getSupportedTypes", contextClass).invoke(parser, parseContext);
            List<String> names = new ArrayList<String>();
            for (Object type : types) {
                Object leaf = parser;
                for (int depth = 0; depth < 8; depth++) {
                    java.lang.reflect.Method getParsers = null;
                    try { getParsers = leaf.getClass().getMethod("getParsers", contextClass); } catch (NoSuchMethodException e) { }
                    if (getParsers != null) {
                        Object next = ((Map<?, ?>) getParsers.invoke(leaf, parseContext)).get(type);
                        if (next == null || next == leaf) break;
                        leaf = next;
                        continue;
                    }
                    java.lang.reflect.Method wrapped = null;
                    try { wrapped = leaf.getClass().getMethod("getWrappedParser"); } catch (NoSuchMethodException e) { }
                    if (wrapped == null) break;
                    leaf = wrapped.invoke(leaf);
                }
                names.add(type + "=" + leaf.getClass().getName().replace("org.apache.tika.parser.", ""));
            }
            Collections.sort(names);
            for (String name : names) out.println("tika\t" + name);
        } finally {
            Thread.currentThread().setContextClassLoader(previous);
        }
        break;
    }
}
%><%
response.setContentType("text/plain");
response.setCharacterEncoding("UTF-8");
Session s = resourceResolver.adaptTo(Session.class);
if (request.getParameter("read") != null) {
    read(sling, request.getParameter("read"), out);
} else if (request.getParameter("versions") != null) {
    versions(s, request.getParameter("versions"), out);
} else if (request.getParameter("environment") != null) {
    environment(request.getParameter("environment"), out);
} else {
    try {
        run(s, sling, request.getParameter("batch"), out);
    } catch (Throwable e) {
        s.refresh(false);
        Throwable cause = e instanceof java.lang.reflect.InvocationTargetException ? e.getCause() : e;
        StringBuilder chain = new StringBuilder(String.valueOf(cause));
        for (Throwable c = cause.getCause(); c != null && c != cause; c = c.getCause()) chain.append(" | caused by ").append(c);
        out.println("refused\t" + chain.toString().replace('\n', ' '));
    }
}
%>
