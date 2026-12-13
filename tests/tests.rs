use std::assert_matches;
use std::collections::HashMap;
use std::fmt::Debug;

use rusqlite::types::Value;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use serde_rusqlite::{
	columns_from_statement, from_row, from_row_with_columns, from_rows, from_rows_ref, to_params, to_params_named,
	to_params_named_with_fields, Error,
};

fn make_connection() -> rusqlite::Connection {
	make_connection_with_spec(
		"
		f_integer INT CHECK(typeof(f_integer) IN ('integer', 'null')),
		f_real REAL CHECK(typeof(f_real) IN ('real', 'null')),
		f_text TEXT CHECK(typeof(f_text) IN ('text', 'null')),
		f_blob BLOB CHECK(typeof(f_blob) IN ('blob', 'null')),
		f_null INT CHECK(typeof(f_null) IN ('integer', 'null'))
	",
	)
}

fn make_connection_with_spec(table_spec: &str) -> rusqlite::Connection {
	let con = rusqlite::Connection::open_in_memory().unwrap();
	con.execute(&format!("CREATE TABLE test({table_spec})"), []).unwrap();
	con
}

fn deser_select<D: DeserializeOwned>(expressions: &str) -> Result<D, Error> {
	let con = make_connection();
	let mut stmt = con.prepare(&format!("SELECT {expressions}"))?;
	let mut rows = stmt.query([])?;
	from_row(rows.next()?.unwrap())
}

fn test_value_same<T: Serialize + DeserializeOwned + PartialEq + Debug>(db_type: &str, src: &T) {
	test_values(db_type, src, src)
}

fn test_values<D: DeserializeOwned + PartialEq + Debug>(db_type: &str, value_ser: &impl Serialize, value_de: &D) {
	test_values_with_cmp_fn::<_, _, &dyn Fn(&D, &D) -> bool>(db_type, value_ser, value_de, None)
}

fn test_values_with_cmp_fn<S, D, F>(db_type: &str, value_ser: &S, value_de: &D, comparison_fn: Option<F>)
where
	S: Serialize,
	D: DeserializeOwned + PartialEq + Debug,
	F: Fn(&D, &D) -> bool,
{
	let con = make_connection_with_spec(&format!("test_column {db_type}"));
	// serialization
	con.execute("INSERT INTO test(test_column) VALUES(?)", to_params(value_ser).unwrap())
		.unwrap();
	// deserialization
	let mut stmt = con.prepare("SELECT * FROM test").unwrap();
	let mut res = stmt.query_and_then([], from_row::<D>).unwrap();
	let row = res.next().expect("expected one row after insertion").unwrap();
	assert!(res.next().is_none(), "expected exactly one row after insertion");
	match comparison_fn {
		None => assert_eq!(*value_de, row),
		Some(comparison_fn) => assert!(
			comparison_fn(&row, value_de),
			"value after deserialization is not the same as before"
		),
	}
}

#[test]
fn test_bool() {
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &false);
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &true);

	let values = deser_select::<(bool, bool, bool, bool)>("-1, 2, 0.0, -0.5").unwrap();
	assert_eq!((true, true, false, true), values);
}

#[test]
fn test_int() {
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &0_i8);
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &-9881_i16);
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &16526_i32);
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &-18968298731236_i64);
}

#[test]
fn test_uint() {
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &112_u8);
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &7162u16);
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &98172983_u32);
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &98169812698712987_u64);
	let max = i64::MAX as u64;
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &max);
	for value in [max + 1, u64::MAX] {
		assert_matches!(to_params(value).err(), Some(Error::ValueTooLarge(_)), "{value}");
	}
}

#[test]
fn test_float() {
	test_value_same("REAL CHECK(typeof(test_column) == 'real')", &0.3_f32);
	test_value_same("REAL CHECK(typeof(test_column) == 'real')", &-54.7612_f64);
	test_value_same("REAL CHECK(typeof(test_column) == 'real')", &f64::NEG_INFINITY);
	test_value_same("REAL CHECK(typeof(test_column) == 'real')", &f64::INFINITY);
	test_value_same("REAL CHECK(typeof(test_column) == 'real')", &f32::NEG_INFINITY);
	test_value_same("REAL CHECK(typeof(test_column) == 'real')", &f32::INFINITY);
	// can't compare 2 NaN's directly, so using a custom comparison function
	test_values_with_cmp_fn(
		"REAL CHECK(typeof(test_column) == 'null')",
		&f64::NAN,
		&f64::NAN,
		Some(|db: &f64, value: &f64| db.is_nan() && value.is_nan()),
	);
	test_values_with_cmp_fn(
		"REAL CHECK(typeof(test_column) == 'null')",
		&f32::NAN,
		&f32::NAN,
		Some(|db: &f32, value: &f32| db.is_nan() && value.is_nan()),
	);
	let values = deser_select::<(Option<f32>, Option<f64>)>("NULL, NULL").unwrap();
	assert_eq!((None, None), values);
}

#[test]
fn test_string() {
	const TEXT: &str = "TEXT CHECK(typeof(test_column) == 'text')";
	for ch in ['a', 'é', '🦀'] {
		test_value_same(TEXT, &ch);
	}
	test_value_same(TEXT, &"Ünicódé".to_owned());
	for val in ["test string", "Ünicódé"] {
		test_values(TEXT, &val, &val.to_owned());
	}
}

#[test]
fn test_bytes() {
	const BLOB: &str = "BLOB CHECK(typeof(test_column) == 'blob')";
	for val in [b"123456".as_slice(), b"", b"\x00\xff\x00"] {
		let bytes = serde_bytes::Bytes::new(val);
		test_values(BLOB, &bytes, &val.to_vec());
		test_values(BLOB, &bytes, &serde_bytes::ByteBuf::from(val.to_vec()));
		// A Vec<u8> inside a tuple binds as a single BLOB.
		test_value_same(BLOB, &(val.to_vec(),));
	}
}

#[test]
fn test_nullable() {
	test_value_same("INT CHECK(typeof(test_column) == 'integer')", &Some(18));
	test_value_same::<Option<i64>>("INT CHECK(typeof(test_column) == 'null')", &None);
	test_value_same("INT CHECK(typeof(test_column) == 'null')", &());
}

#[test]
fn test_enum() {
	#[derive(Deserialize, Serialize, Debug, PartialEq)]
	enum Test {
		A,
		Newtype(i64),
		Tuple(i64, i64),
		Struct { id: i64 },
	}
	test_value_same("TEXT CHECK(typeof(test_column) == 'text')", &Test::A);
	assert_matches!(deser_select::<Test>("'Unknown'"), Err(Error::Deserialization { .. }));
	for variant in ["'Newtype'", "'Tuple'", "'Struct'"] {
		assert_matches!(deser_select::<Test>(variant), Err(Error::Unsupported(_)), "{variant}");
	}
}

#[test]
fn test_unsupported_params() {
	#[derive(Serialize)]
	struct Record<T> {
		value: T,
	}

	let record = Record { value: 1 };
	let map = HashMap::from([("key", 1)]);
	assert_matches!(to_params(&record).err(), Some(Error::Unsupported(_)));
	assert_matches!(to_params(&map).err(), Some(Error::Unsupported(_)));

	assert_matches!(to_params_named(1).err(), Some(Error::Unsupported(_)));
	assert_matches!(to_params_named((1, 2)).err(), Some(Error::Unsupported(_)));
	assert_matches!(to_params_named(vec![1, 2]).err(), Some(Error::Unsupported(_)));
	assert_matches!(to_params_named(HashMap::from([(1, 2)])).err(), Some(Error::Unsupported(_)));

	// Each field must fit in one SQLite value. Only byte sequences can become BLOBs.
	assert_matches!(to_params_named(Record { value: record }).err(), Some(Error::Unsupported(_)));
	assert_matches!(to_params_named(Record { value: map }).err(), Some(Error::Unsupported(_)));
	assert_matches!(
		to_params_named(Record { value: vec![1_i32] }).err(),
		Some(Error::Unsupported(_))
	);
}

#[test]
fn test_map() {
	{
		let con = make_connection_with_spec(
			"
			field_1 INT CHECK(typeof(field_1) == 'integer'),
			field_2 INT CHECK(typeof(field_2) == 'integer'),
			field_3 INT CHECK(typeof(field_3) == 'integer')
		",
		);
		// serialization
		let mut src = HashMap::<String, i64>::new();
		src.insert("field_2".into(), 2);
		src.insert("field_1".into(), 1);
		src.insert("field_3".into(), 3);
		con.execute(
			"INSERT INTO test VALUES(:field_1, :field_2, :field_3)",
			&*to_params_named(&src).unwrap().to_slice(),
		)
		.unwrap();
		// deserialization with columns
		let mut stmt = con.prepare("SELECT * FROM test").unwrap();
		{
			let columns = columns_from_statement(&stmt);
			let mut res = stmt
				.query_and_then([], |row| from_row_with_columns::<HashMap<String, i64>>(row, &columns))
				.unwrap();
			assert_eq!(src, res.next().unwrap().unwrap());
		}
		// deserialization without columns
		{
			let mut res = stmt.query_and_then([], from_row::<HashMap<String, i64>>).unwrap();
			assert_eq!(src, res.next().unwrap().unwrap());
		}
	}

	{
		let con = make_connection_with_spec(
			"
			a INT CHECK(typeof(a) == 'integer'),
			b INT CHECK(typeof(b) == 'integer'),
			c INT CHECK(typeof(c) == 'integer')
		",
		);
		// serialization
		let mut src = HashMap::<char, i64>::new();
		src.insert('a', 2);
		src.insert('b', 1);
		src.insert('c', 3);
		con.execute(
			"INSERT INTO test VALUES(:a, :b, :c)",
			to_params_named(&src).unwrap().to_slice().as_slice(),
		)
		.unwrap();
		let mut stmt = con.prepare("SELECT * FROM test").unwrap();
		// deserialization with columns
		{
			let columns = columns_from_statement(&stmt);
			let mut res = stmt
				.query_and_then([], |row| from_row_with_columns::<HashMap<char, i64>>(row, &columns))
				.unwrap();
			assert_eq!(src, res.next().unwrap().unwrap());
		}
		// swap the first two keys and omit the third column
		{
			let columns = ["b".to_owned(), "a".to_owned()];
			let mut res = stmt
				.query_and_then([], |row| from_row_with_columns::<HashMap<char, i64>>(row, &columns))
				.unwrap();
			assert_eq!(HashMap::from([('b', 2), ('a', 1)]), res.next().unwrap().unwrap());
		}
	}
}

#[test]
fn test_serde_json_value() {
	let con = make_connection();

	// All five SQLite storage classes in one row.
	{
		let mut stmt = con
			.prepare("SELECT 'test 1' AS field_1, 'test 2' AS field_2, -42 AS i, 1.5 AS r, NULL AS n, X'00FF' AS b")
			.unwrap();
		let res = from_rows::<HashMap<String, serde_json::Value>>(stmt.query([]).unwrap());
		let res = res.collect::<Result<Vec<_>, Error>>().unwrap();
		let expected = HashMap::from([
			("field_1".to_owned(), json!("test 1")),
			("field_2".to_owned(), json!("test 2")),
			("i".to_owned(), json!(-42)),
			("r".to_owned(), json!(1.5)),
			("n".to_owned(), serde_json::Value::Null),
			("b".to_owned(), json!([0, 255])),
		]);
		assert_eq!(&[expected], res.as_slice());
	}

	// A top-level JSON scalar.
	{
		let mut stmt = con.prepare("SELECT 'test 1'").unwrap();
		let res = from_rows::<serde_json::Value>(stmt.query([]).unwrap());
		let res = res.collect::<Result<Vec<_>, Error>>().unwrap();
		assert_eq!(&[json!("test 1")], res.as_slice());
	}
}

#[test]
fn test_tuple() {
	let con = make_connection();
	type Test = (i64, f64, String, Vec<u8>, Option<i64>);
	// serialization
	let src: Test = (34, 76.4, "the test".into(), vec![10, 20, 30], Some(9));
	con.execute("INSERT INTO test VALUES(?, ?, ?, ?, ?)", to_params(&src).unwrap())
		.unwrap();
	{
		let mut stmt = con.prepare("SELECT * FROM test").unwrap();
		let mut res = stmt.query_and_then([], from_row::<Test>).unwrap();
		assert_eq!(src, res.next().unwrap().unwrap());
	}

	// too few columns
	{
		let mut stmt = con.prepare("SELECT f_integer FROM test").unwrap();
		let mut rows = stmt.query([]).unwrap();
		let row = rows.next().unwrap().unwrap();

		assert_matches!(from_row::<(i64, i64)>(row), Err(Error::Deserialization { column: None, .. }));
		assert_matches!(
			from_row::<(String, i64)>(row),
			Err(Error::Deserialization { column: None, .. })
		);
	}

	// column names as context for conversion errors
	{
		let mut stmt = con.prepare("SELECT f_integer, f_text FROM test").unwrap();
		let mut rows = stmt.query([]).unwrap();
		let row = rows.next().unwrap().unwrap();

		assert_matches!(from_row::<(i64, i64)>(row), Err(Error::Deserialization { column: Some(name), .. }) if name == "f_text");

		assert_matches!(
			from_row_with_columns::<(i64, i64)>(row, &[]),
			Err(Error::Deserialization { column: None, .. })
		);
		assert_eq!((src.0, src.2), from_row_with_columns::<(i64, String)>(row, &[]).unwrap());
	}
}

#[test]
fn test_from_rows() {
	let con = make_connection();

	// Wrap an empty result set before reading any rows.
	{
		let mut stmt = con.prepare("SELECT 1 WHERE 0").unwrap();
		let mut rows = from_rows::<i64>(stmt.query([]).unwrap());
		assert!(rows.next().is_none());
		assert!(rows.next().is_none());
	}

	// Borrow the first row, then resume at the second row with the owning iterator.
	{
		let mut stmt = con.prepare("VALUES (1), (2), ('bad'), (3)").unwrap();
		let mut rows = stmt.query([]).unwrap();
		let mut borrowed = from_rows_ref::<i64>(&mut rows);
		assert_eq!(1, borrowed.next().unwrap().unwrap());
		let mut owned = from_rows::<i64>(rows);
		assert_eq!(2, owned.next().unwrap().unwrap());
		assert_matches!(owned.next(), Some(Err(Error::Deserialization { .. })));
		assert_eq!(3, owned.next().unwrap().unwrap());
		assert!(owned.next().is_none());
		assert!(owned.next().is_none());
	}

	// Exhaust the underlying rows before wrapping them.
	{
		let mut stmt = con.prepare("SELECT 1").unwrap();
		let mut rows = stmt.query([]).unwrap();
		assert!(rows.next().unwrap().is_some());
		assert!(rows.next().unwrap().is_none());

		let mut borrowed = from_rows_ref::<i64>(&mut rows);
		assert!(borrowed.next().is_none());
		assert!(borrowed.next().is_none());

		let mut owned = from_rows::<i64>(rows);
		assert!(owned.next().is_none());
		assert!(owned.next().is_none());
	}
}

#[test]
fn test_struct_with_newtype_field() {
	#[derive(Deserialize, Debug, PartialEq)]
	struct Id(i64);

	#[derive(Deserialize, Debug, PartialEq)]
	struct Record {
		id: Id,
	}

	let con = make_connection();
	let mut stmt = con.prepare("SELECT 1 AS other, 42 AS id").unwrap();
	let mut rows = stmt.query([]).unwrap();
	let row = rows.next().unwrap().unwrap();

	assert_eq!(Record { id: Id(42) }, from_row::<Record>(row).unwrap());
}

#[test]
fn test_struct() {
	{
		#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
		struct Test(i64);
		test_value_same("INT CHECK(typeof(test_column) == 'integer')", &Test(891287912));
	}
	{
		#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
		struct Test;
		test_value_same("TEXT CHECK(typeof(test_column) == 'text')", &Test);
		assert_matches!(deser_select::<Test>("'Other'"), Err(Error::Deserialization { .. }));
	}
	{
		let con = make_connection();
		#[derive(Deserialize, Serialize, Debug, PartialEq)]
		struct Test {
			f_integer: i64,
			f_real: f64,
			f_text: String,
			f_blob: Vec<u8>,
			f_null: Option<i64>,
		}
		#[derive(Serialize)]
		struct TestRef<'a> {
			f_integer: i64,
			f_real: f64,
			f_text: &'a str,
			f_blob: &'a [u8],
			f_null: Option<i64>,
		}
		// serialization
		let src = Test {
			f_integer: 10,
			f_real: 65.3,
			f_text: "the test".into(),
			f_blob: vec![0, 1, 2],
			f_null: None,
		};
		let src_ref = TestRef {
			f_integer: src.f_integer,
			f_real: src.f_real,
			f_text: &src.f_text,
			f_blob: &src.f_blob,
			f_null: src.f_null,
		};
		con.execute(
			"INSERT INTO test VALUES(:f_integer, :f_real, :f_text, :f_blob, :f_null)",
			to_params_named(src_ref).unwrap().to_slice().as_slice(),
		)
		.unwrap();
		let mut stmt = con.prepare("SELECT * FROM test").unwrap();
		let mut res = stmt.query_and_then([], from_row::<Test>).unwrap();
		assert_eq!(src, res.next().unwrap().unwrap());
	}

	{
		let con = make_connection();
		#[derive(Deserialize, Serialize, Debug, PartialEq)]
		struct Test {
			#[serde(with = "serde_bytes")]
			f_blob: Vec<u8>,
			f_integer: i64,
			f_text: String,
			f_null: Option<i64>,
			f_real: f64,
		}
		// serialization
		let src = Test {
			f_blob: vec![5, 10, 15],
			f_integer: 10,
			f_real: -65.3,
			f_text: "".into(),
			f_null: Some(43),
		};
		con.execute(
			"INSERT INTO test VALUES(:f_integer, :f_real, :f_text, :f_blob, :f_null)",
			to_params_named(&src).unwrap().to_slice().as_slice(),
		)
		.unwrap();

		let mut stmt = con.prepare("SELECT * FROM test").unwrap();
		{
			let mut res = from_rows::<Test>(stmt.query([]).unwrap());
			assert_eq!(src, res.next().unwrap().unwrap());
		}

		// swap the two integer fields using custom column names
		let mut rows = stmt.query([]).unwrap();
		let row = rows.next().unwrap().unwrap();
		let columns = ["f_null", "f_real", "f_text", "f_blob", "f_integer"].map(str::to_owned);
		assert_eq!(
			Test {
				f_integer: 43,
				f_null: Some(10),
				..src
			},
			from_row_with_columns::<Test>(row, &columns).unwrap()
		);
		assert_matches!(from_row_with_columns::<Test>(row, &[]), Err(Error::Deserialization { .. }));
	}
}

#[test]
fn test_attrs() {
	let con = make_connection();
	#[derive(Serialize, Debug, PartialEq)]
	struct Test {
		#[serde(rename = "f_real")]
		custom_real: f64,
		f_integer: i64,
		f_blob: Vec<u8>,
		f_null: Option<i64>,
		f_text: String,
	}
	let src = Test {
		f_blob: vec![5, 10, 15],
		f_integer: 10,
		custom_real: -65.3,
		f_text: "test".into(),
		f_null: Some(43),
	};
	con.execute(
		"INSERT INTO test VALUES(:f_integer, :f_real, :f_text, :f_blob, :f_null)",
		to_params_named(&src).unwrap().to_slice().as_slice(),
	)
	.unwrap();
	#[derive(Deserialize, Debug, PartialEq)]
	struct TestDeser {
		f_blob: Vec<u8>,
		#[serde(alias = "f_real")]
		custom_real: f64,
		#[serde(default = "default_string")]
		f_text: String,
		#[serde(default)]
		f_integer: i64,
		f_null: Option<i64>,
	}

	fn default_string() -> String {
		"default".into()
	}

	let mut stmt = con.prepare("SELECT f_real, f_blob, f_null FROM test").unwrap();
	{
		let mut res = from_rows::<TestDeser>(stmt.query([]).unwrap());
		let row = res.next().unwrap().unwrap();
		assert_eq!(i64::default(), row.f_integer);
		assert_eq!(src.custom_real, row.custom_real);
		assert_eq!(default_string(), row.f_text);
		assert_eq!(src.f_blob, row.f_blob);
		assert_eq!(src.f_null, row.f_null);
	}
}

#[test]
fn test_deser_err() {
	let con = make_connection();
	#[derive(Serialize, Debug, PartialEq)]
	struct Ser {
		f_real: f64,
		f_text: String,
	}
	let src = Ser {
		f_real: -65.3,
		f_text: "test".to_string(),
	};
	con.execute(
		"INSERT INTO test(f_real, f_text) VALUES(:f_real, :f_text)",
		to_params_named(src).unwrap().to_slice().as_slice(),
	)
	.unwrap();
	#[derive(Deserialize, Debug, PartialEq)]
	struct Deser {
		f_real: f64,
		f_text: i64,
	}

	let mut stmt = con.prepare("SELECT f_real, f_text FROM test").unwrap();
	{
		let mut res = from_rows::<Deser>(stmt.query([]).unwrap());
		assert_matches!(res.next(), Some(Err(Error::Deserialization { column: Some(field), .. })) if field == "f_text");
	}
}

#[test]
fn test_to_params_named_with_fields() {
	#[derive(Debug, Serialize, Deserialize)]
	struct Food {
		#[serde(rename = "id")]
		food_id: i32,
		name: String,
		flavor: String,
		color: String,
		expiration: String,
	}

	let item = Food {
		food_id: 15,
		name: "Snickers bar".to_string(),
		flavor: "choco and caramel".to_string(),
		color: "brown".to_string(),
		expiration: "2021-04-05".to_string(),
	};

	let cases: &[(&[&str], &[&str])] = &[
		(&[], &[":id", ":name", ":flavor", ":color", ":expiration"]),
		(&["unknown"], &[]),
		(&["food_id"], &[]),
		(&["id", "id", "unknown"], &[":id"]),
	];
	for &(fields, expected) in cases {
		let plucked = to_params_named_with_fields(&item, fields).unwrap();
		let names = plucked.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>();
		assert_eq!(expected, names.as_slice(), "fields = {fields:?}");
	}

	let plucked = to_params_named_with_fields(item, &["flavor", "id"]).unwrap();
	let params = plucked.to_slice();
	let names = params.iter().map(|(name, _)| *name).collect::<Vec<_>>();
	assert_eq!([":id", ":flavor"], names.as_slice());

	let con = make_connection();
	let values: (Value, Value) = con
		.query_row("SELECT :id, :flavor", params.as_slice(), |row| Ok((row.get(0)?, row.get(1)?)))
		.unwrap();
	assert_eq!((Value::Integer(15), Value::Text("choco and caramel".into())), values);

	// Filtering must happen before attempting to serialize the excluded value.
	let map = HashMap::from([("id", 42_u64), ("overflow", u64::MAX)]);
	assert_matches!(to_params_named(&map).err(), Some(Error::ValueTooLarge(_)));
	let params = to_params_named_with_fields(&map, &["id"]).unwrap();
	assert_eq!(1, params.len());
	assert_eq!(":id", params[0].0);
}
