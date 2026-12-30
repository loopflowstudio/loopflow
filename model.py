from pathlib import Path
import re
d=Path('rust/loopflow-model/src')
p=d/'id.rs'
s=p.read_text().replace("    input: &'a str,","    pub input: &'a str,")
s=s[:s.index('    /// Also admit')]+s[s.index('    /// A flat'):]
s=s.replace('value == self.id()', 'self.exact_id.as_ref().is_some_and(|id| value == id.as_str())')
raw=s[s.index('            /// Released'):s.index('\n        }\n\n        impl Default')]
s=s.replace(raw,'')
a=s.index("        impl<'de> serde::Deserialize")
b=s.index('    };\n}',a)
loose=s[a:b]
c=s.index('        impl From<$name> for String')
e=s.index('        impl serde::Serialize',c)
f=s.index("        impl<'de> serde::Deserialize",e)
g=s.index('    };\n}',f)
strict=s[c:e]+s[f:g].replace('String::deserialize','<String as serde::Deserialize>::deserialize')
s=s[:c]+s[e:f]+'''        prefixed_uuid_id!(@strict_traits $name);
'''+s[g:]
s=s[:a]+'''    };
    ($name:ident, $prefix:literal, $error:ty, $invalid:path, lenient) => {
        $crate::prefixed_uuid_id!(@base $name, $prefix, $error, $invalid);
        impl $name {
'''+raw+'''
        }

'''+loose+'''    };
    ($name:ident, $prefix:literal, $error:ty, $invalid:path) => {
        $crate::prefixed_uuid_id!(@base $name, $prefix, $error, $invalid, PartialOrd, Ord);
        $crate::prefixed_uuid_id!(@strict_traits $name);
    };
    (@strict_traits $name:ident) => {
'''+strict+s[b:]
s=s.replace('    ($name:ident, $prefix:literal, $error:ty, $invalid:path) => {\n        #[derive(Debug','    (@base $name:ident, $prefix:literal, $error:ty, $invalid:path $(, $extra:ident)*) => {\n        #[derive($($extra,)* Debug')
s=s.replace('IdError, IdError);','IdError, IdError, lenient);')
s=s.replace('uuid_id!(TraceId);','''
macro_rules! work_id_from {
    ($ty:ty) => {
        impl From<$ty> for WorkId {
            fn from(id: $ty) -> Self {
                Self(id.into())
            }
        }

        impl From<&$ty> for WorkId {
            fn from(id: &$ty) -> Self {
                Self(id.as_str().to_owned())
            }
        }
    };
}

use crate::durable::{ProjectId, RepositoryId, WorkRef};

work_id_from!(WaveId);
work_id_from!(RepositoryId);
work_id_from!(ProjectId);

impl From<WorkRef> for WorkId {
    fn from(work: WorkRef) -> Self {
        match work {
            WorkRef::Repository(id) => id.into(),
            WorkRef::Wave(id) => id.into(),
            WorkRef::Project(id) => id.into(),
            WorkRef::Task(id) => id,
        }
    }
}

impl From<&WorkRef> for WorkId {
    fn from(work: &WorkRef) -> Self {
        Self(work.id().to_owned())
    }
}

uuid_id!(TraceId);''')
s=s.replace('    fn work_ids_keep_saved_identities()', '''    fn work_scope_ids_validate_json_and_sql_before_conversion() {
        use super::{ProjectId, RepositoryId, WorkRef};
        let db = rusqlite::Connection::open_in_memory().unwrap();
        for bad in ["github.com/acme/app", "repo_bad", "proj_bad", WorkId::PERSONAL_ROOT_ID] {
            assert!(serde_json::from_value::<RepositoryId>(bad.into()).is_err());
            assert!(serde_json::from_value::<ProjectId>(bad.into()).is_err());
            assert!(db.query_row("SELECT ?1", [bad], |r| r.get::<_, RepositoryId>(0)).is_err());
            assert!(db.query_row("SELECT ?1", [bad], |r| r.get::<_, ProjectId>(0)).is_err());
        }
        let repo = RepositoryId::new();
        let saved: RepositoryId = db.query_row("SELECT ?1", [&repo], |r| r.get(0)).unwrap();
        assert_eq!(saved, repo);
        let wave = WaveId::new();
        let project = ProjectId::for_wave(&wave);
        assert!(project.made_as(wave.as_str()));
        for work in [WorkRef::Repository(repo), WorkRef::Project(project), WorkRef::Wave(wave), WorkRef::Task(WorkId::new())] {
            let expected = WorkId::parse(work.id()).unwrap();
            assert_eq!(WorkId::from(&work), expected);
            assert_eq!(WorkId::from(work), expected);
        }
    }

    #[test]
    fn work_ids_keep_saved_identities()''')
p.write_text(s)
for p in [d/'durable.rs',Path('rust/loopflow-storage/src/rental.rs')]:
 s=re.sub(r'(prefixed_uuid_id!\(\s*(?!RepositoryId|ProjectId)\w+,[^)]*?::InvalidId)\n',r'\1, lenient\n',p.read_text())
 if p.name=='durable.rs':
  s=s[:s.index(' record. A historical')]+''' record.
    pub fn for_wave(wave: &WaveId) -> Self {
        let uuid = uuid::Uuid::parse_str(wave.as_str()).expect("WaveId is a UUID");
'''+s[s.index('        Self(format!("proj_'):]
  s=s[:s.index('        let own =')]+'''        let own = uuid::Uuid::parse_str(&self.0["proj_".len()..]).expect("ProjectId contains a UUID");
        uuid::Uuid::parse_str(external) == Ok(own)
'''+s[s.index('    }\n}',s.index('        let own =')):]
 p.write_text(s)
