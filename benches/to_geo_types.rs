use criterion::{Criterion, black_box, criterion_group, criterion_main};
use std::convert::TryFrom;

fn benchmark_group(c: &mut Criterion) {
    let geojson_str = include_str!("../tests/fixtures/countries.geojson");
    let geojson = geojson_str.parse::<geojson::GeoJson>().unwrap();

    #[cfg(feature = "geo-types")]
    {
        use geojson::{GeoJson, GeometryValue, Position};

        let GeoJson::FeatureCollection(collection) = &geojson else {
            panic!("countries fixture is a FeatureCollection");
        };
        let geometries: Vec<GeometryValue> = collection
            .features
            .iter()
            .filter_map(|feature| feature.geometry.as_ref())
            .map(|geometry| geometry.value.clone())
            .collect();
        let multi_point = GeometryValue::MultiPoint {
            coordinates: geometries
                .iter()
                .flat_map(|geometry| match geometry {
                    GeometryValue::Polygon { coordinates } => vec![coordinates.clone()],
                    GeometryValue::MultiPolygon { coordinates } => coordinates.clone(),
                    _ => vec![],
                })
                .flatten()
                .flatten()
                .collect::<Vec<Position>>(),
        };

        c.bench_function("Convert to geo-types", |b| {
            b.iter(|| black_box(geo_types::GeometryCollection::<f64>::try_from(&geojson).unwrap()));
        });

        let geometry_collection = include_str!("../tests/fixtures/geometry_collection.geojson")
            .parse::<GeoJson>()
            .unwrap();
        c.bench_function("Convert GeometryCollection to geo-types", |b| {
            b.iter(|| {
                black_box(
                    geo_types::GeometryCollection::<f64>::try_from(&geometry_collection).unwrap(),
                )
            });
        });

        c.bench_function("Convert geometry values to geo-types", |b| {
            b.iter(|| {
                for geometry in &geometries {
                    black_box(geo_types::Geometry::<f64>::try_from(geometry).unwrap());
                }
            });
        });

        c.bench_function("Convert multi point to geo-types", |b| {
            b.iter(|| black_box(geo_types::MultiPoint::<f64>::try_from(&multi_point).unwrap()));
        });
    }
}

criterion_group!(benches, benchmark_group);
criterion_main!(benches);
