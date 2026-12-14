// Copyright 2015 The GeoRust Developers
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//  http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
#![allow(deprecated)]

use crate::{Feature, Result};

use serde::Deserialize;
use std::io::{self, Read};
use std::marker::PhantomData;

// TODO: Eventually make this private - and expose only FeatureReader.
#[deprecated(
    since = "0.24.0",
    note = "use FeatureReader::from_reader(io).features() instead"
)]
/// Iteratively deserialize individual features from a stream containing a
/// GeoJSON [`FeatureCollection`](struct@crate::FeatureCollection)
///
/// This has the benefit of not having to wait until the end of the
/// stream to get results, and avoids having to allocate memory for the complete collection.
///
/// Based on example code found at <https://github.com/serde-rs/serde/issues/903#issuecomment-297488118>.
///
/// [GeoJSON Format Specification § 3.3](https://datatracker.ietf.org/doc/html/rfc7946#section-3.3)
pub struct FeatureIterator<'de, R, D = Feature> {
    reader: R,
    state: State,
    output: PhantomData<D>,
    lifetime: PhantomData<&'de ()>,
}

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Copy, Clone)]
enum State {
    BeforeFeatures,
    DuringFeatures,
    AfterFeatures,
}

impl<R, D> FeatureIterator<'_, R, D> {
    pub fn new(reader: R) -> Self {
        FeatureIterator {
            reader,
            state: State::BeforeFeatures,
            output: PhantomData,
            lifetime: PhantomData,
        }
    }
}

impl<R: io::Read, D> FeatureIterator<'_, R, D> {
    fn next_non_whitespace(&mut self) -> Result<u8> {
        let mut byte = [0];
        loop {
            self.reader.read_exact(&mut byte)?;
            if !byte[0].is_ascii_whitespace() {
                return Ok(byte[0]);
            }
        }
    }

    fn read_json<'de, T: Deserialize<'de>>(&mut self, first: u8) -> Result<T> {
        let prefix = [first];
        let reader = prefix.as_slice().chain(&mut self.reader);
        Ok(T::deserialize(&mut serde_json::Deserializer::from_reader(
            reader,
        ))?)
    }

    fn seek_to_features(&mut self) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "lowercase")]
        enum Field {
            Features,
            #[serde(other)]
            Other,
        }
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a top-level features array",
            )
        };
        if self.next_non_whitespace()? != b'{' {
            return Err(invalid().into());
        }
        loop {
            let mut byte = self.next_non_whitespace()?;
            let is_features = if byte == b'"' {
                let key = self.read_json::<Field>(byte)?;
                byte = self.next_non_whitespace()?;
                matches!(key, Field::Features)
            } else {
                // Older callers also use unquoted field names.
                let mut key = String::new();
                while byte.is_ascii_alphanumeric() || byte == b'_' {
                    key.push(char::from(byte));
                    byte = self.next_non_whitespace()?;
                }
                key == "features"
            };
            if byte != b':' {
                return Err(invalid().into());
            }

            let value = self.next_non_whitespace()?;
            if is_features {
                if value != b'[' {
                    return Err(invalid().into());
                }
                return Ok(());
            }

            // Skip nested arrays, objects and strings without materializing them.
            // A number parser can read one byte ahead, consuming the separator.
            let separator = if value == b'-' || value.is_ascii_digit() {
                let mut next = self.next_non_whitespace()?;
                while matches!(next, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                    next = self.next_non_whitespace()?;
                }
                next
            } else {
                self.read_json::<serde::de::IgnoredAny>(value)?;
                self.next_non_whitespace()?
            };
            if separator != b',' {
                return Err(invalid().into());
            }
        }
    }

    fn next_feature<'de>(&mut self) -> Result<Option<D>>
    where
        D: Deserialize<'de>,
    {
        // Errors while seeking should be reported once. Resume iteration only
        // when positioned at a feature, as before.
        match std::mem::replace(&mut self.state, State::AfterFeatures) {
            State::BeforeFeatures => {
                self.seek_to_features()?;
                let first = self.next_non_whitespace()?;
                if first == b']' {
                    return Ok(None);
                }
                self.state = State::DuringFeatures;
                self.read_json(first).map(Some)
            }
            State::DuringFeatures => match self.next_non_whitespace()? {
                b',' => {
                    self.state = State::DuringFeatures;
                    let mut de = serde_json::Deserializer::from_reader(&mut self.reader);
                    D::deserialize(&mut de).map(Some).map_err(Into::into)
                }
                b']' => Ok(None),
                other => Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("next byte: {}", char::from(other)),
                )
                .into()),
            },
            State::AfterFeatures => Ok(None),
        }
    }
}

impl<'de, R, D> Iterator for FeatureIterator<'de, R, D>
where
    R: io::Read,
    D: Deserialize<'de>,
{
    type Item = Result<D>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_feature().transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Geometry, GeometryValue};

    use serde_json::json;
    use std::io::BufReader;

    fn fc() -> &'static str {
        r#"
      {
        "type": "FeatureCollection",
        "features": [
          {
            "type": "Feature",
            "geometry": {
              "type": "Point",
              "coordinates": [102.0, 0.5]
            },
            "properties": {
              "prop0": "value0"
            }
          },
          {
            "type": "Feature",
            "geometry": {
              "type": "LineString",
              "coordinates": [
                [102.0, 0.0], [103.0, 1.0], [104.0, 0.0], [105.0, 1.0]
              ],
              "foreign_geometry_member": "foo",
              "foreign_geometry_member2": "foo2"
            },
            "properties": {
              "prop0": "value0",
              "prop1": 0.0
            }
          },
          {
            "type": "Feature",
            "geometry": {
              "type": "Polygon",
              "coordinates": [
                [
                  [100.0, 0.0], [101.0, 0.0], [101.0, 1.0],
                  [100.0, 1.0], [100.0, 0.0]
                ]
              ]
            },
            "properties": {
              "prop0": "value0",
              "prop1": { "this": "that" }
            },
            "foreign_feature_member": "bar"
          }
        ]
      }"#
    }

    #[test]
    fn stream_read_test() {
        let mut fi = FeatureIterator::<_, Feature>::new(BufReader::new(fc().as_bytes()));
        assert_eq!(
            Geometry::new_point([102.0, 0.5]),
            fi.next().unwrap().unwrap().geometry.unwrap()
        );
        {
            assert_eq!(
                Geometry {
                    bbox: None,
                    value: GeometryValue::new_line_string([
                        [102.0, 0.0],
                        [103.0, 1.0],
                        [104.0, 0.0],
                        [105.0, 1.0]
                    ]),
                    foreign_members: Some(
                        json!({
                            "foreign_geometry_member": "foo",
                            "foreign_geometry_member2": "foo2"
                        })
                        .as_object()
                        .unwrap()
                        .clone()
                    )
                },
                fi.next().unwrap().unwrap().geometry.unwrap()
            );
        }
        assert_eq!(
            Geometry::new_polygon([[
                [100.0, 0.0],
                [101.0, 0.0],
                [101.0, 1.0],
                [100.0, 1.0],
                [100.0, 0.0]
            ]]),
            fi.next().unwrap().unwrap().geometry.unwrap()
        );
        assert!(fi.next().is_none());
    }

    #[test]
    fn skips_bbox_before_features() {
        let input = r#"{
            "type":"FeatureCollection",
            "bbox":[100.0, 0.0, 105.0, 1.0],
            "features":[{"type":"Feature","geometry":null,"properties":{"name":"Dinagat"}}]
        }"#;
        let features = crate::FeatureReader::from_reader(input.as_bytes())
            .features()
            .collect::<Result<Vec<_>>>()
            .unwrap();
        assert_eq!(features.len(), 1);
        assert_eq!(features[0].property("name"), Some(&json!("Dinagat")));
    }

    #[test]
    fn only_streams_top_level_features() {
        let input = r#"{
            "metadata": {"features":[{"type":"Feature","geometry":null,"properties":{}}]},
            "note": "escaped \"features\": [",
            "version": 1.5,
            "featu\u0072es": [
                {"type":"Feature","geometry":null,"properties":{"name":"first"}},
                {"type":"Feature","geometry":null,"properties":{"name":"second"}}
            ],
            "type":"FeatureCollection"
        }"#;
        let mut reader = input.as_bytes();
        let first = crate::FeatureReader::from_reader(&mut reader)
            .features()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(first.property("name"), Some(&json!("first")));
        assert!(reader.starts_with(b","));
    }

    #[test]
    fn empty_features_after_foreign_array() {
        let input = br#"{"type":"FeatureCollection","extra":[1,2],"features":[ ]}"#;
        let mut features = crate::FeatureReader::from_reader(&input[..]).features();
        assert!(features.next().is_none());
        assert!(features.next().is_none());
    }

    #[test]
    fn reports_missing_features_instead_of_reading_coordinates() {
        let input = br#"{"type":"Feature","geometry":{"type":"Point","coordinates":[1,2]},"properties":{}}"#;
        let mut features = crate::FeatureReader::from_reader(&input[..]).features();
        let err = features.next().unwrap().unwrap_err();
        assert!(err.to_string().contains("features"));
        assert!(features.next().is_none());
    }

    #[test]
    fn skips_foreign_arrays_when_deserializing_records() {
        #[derive(Deserialize)]
        struct Record {
            geometry: Geometry,
            name: String,
        }

        let input = br#"{
            "type": "FeatureCollection",
            "extra": {"groups": [[0], [1]]},
            "features": [{
                "type": "Feature",
                "geometry": {"type":"Point", "coordinates":[1,2]},
                "properties": {"name":"first"}
            }]
        }"#;
        let mut records = crate::FeatureReader::from_reader(&input[..])
            .deserialize::<Record>()
            .unwrap();
        let record = records.next().unwrap().unwrap();
        assert_eq!(record.name, "first");
        assert_eq!(record.geometry, Geometry::new_point([1., 2.]));
        assert!(records.next().is_none());
    }

    mod field_ordering {
        use super::*;
        use crate::Feature;

        #[test]
        fn type_field_before_features_field() {
            let type_first = r#"
              {
                type: "FeatureCollection",
                features: [
                  {
                    "type": "Feature",
                    "geometry": {
                      "type": "Point",
                      "coordinates": [1.1, 1.2]
                    },
                    "properties": { }
                  },
                  {
                    "type": "Feature",
                    "geometry": {
                      "type": "Point",
                      "coordinates": [2.1, 2.2]
                    },
                    "properties": { }
                  }
                ]
              }
            "#;
            let features: Vec<Feature> =
                FeatureIterator::new(BufReader::new(type_first.as_bytes()))
                    .map(Result::unwrap)
                    .collect();
            assert_eq!(features.len(), 2);
        }

        #[test]
        fn features_field_before_type_field() {
            let type_first = r#"
              {
                features: [
                  {
                    "type": "Feature",
                    "geometry": {
                      "type": "Point",
                      "coordinates": [1.1, 1.2]
                    },
                    "properties": {}
                  },
                  {
                    "type": "Feature",
                    "geometry": {
                      "type": "Point",
                      "coordinates": [2.1, 2.2]
                    },
                    "properties": { }
                  }
                ],
                type: "FeatureCollection"
              }
            "#;
            let features: Vec<Feature> =
                FeatureIterator::new(BufReader::new(type_first.as_bytes()))
                    .map(Result::unwrap)
                    .collect();
            assert_eq!(features.len(), 2);
        }
    }
}
